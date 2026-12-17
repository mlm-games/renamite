//! Editor chrome.
//!
//! Root function matches Repose's `fn app(&mut Scheduler, &RenderContext) -> View`
//! pattern. `Session` holds the whole editor state behind `Rc<RefCell<_>>` so
//! Repose's `Fn` canvas/pointer callbacks can reach it via interior mutability.

#![allow(non_snake_case)]

pub mod color_picker;
pub mod components;
pub mod file;
pub mod panels;
pub mod session;
pub mod shell;
pub mod shortcuts;
pub mod symbols;

use renamite_animation::PlayState;
use renamite_history::ToolId;
use repose_core::{Color, Dp, Modifier, Scheduler, View, remember_auto, request_frame, theme};
use repose_material::material3::{
    CenterAlignedTopAppBar, DropdownMenu, DropdownMenuConfig, DropdownMenuEntry, DropdownMenuItem,
    MenuState, TopAppBarConfig,
};
use repose_platform::RenderContext;
use repose_ui::scroll::{ScrollArea, remember_scroll_state};
use repose_ui::{Box, Column, Row, ViewExt};
use std::cell::Cell;
use std::rc::Rc;
use web_time::Instant;

use components::{CompactIconAction, ToolAction};
use session::{
    EditorMode, PickerTarget, SessionRef, init_session, overlay_anchor, redo_cmd, undo_cmd,
};
use shell::EditorShell;
use symbols::Symbols;

pub fn app(_s: &mut Scheduler, _rc: &RenderContext) -> View {
    let session = init_session(_rc);
    if session.borrow_mut().drain_file_ops() {
        file::run_pending_intent(&session);
    }

    Box(Modifier::new().fill_max_size()).child(EditorShell(session))
}

/// Initialise WASM worker threads.
#[cfg(target_arch = "wasm32")]
pub fn init_wasm() {
    console_error_panic_hook::set_once();
    if web_workers::web::has_spawn_support() {
        let _ = web_sys::console::log_1(&"wasm worker threads: available".into());
    } else {
        let _ = web_sys::console::warn_1(&"wasm worker threads: unavailable (COOP/COEP?)".into());
    }
}

fn EditorModeSwitch(session: SessionRef) -> View {
    let mode = session.borrow().mode;
    Row(Modifier::new().gap(Dp(6.0))).child((
        crate::components::PillIconButton(
            Some(Symbols::draw),
            "Design",
            mode == EditorMode::Design,
            {
                let session = session.clone();
                move || session.borrow_mut().set_mode(EditorMode::Design)
            },
        ),
        crate::components::PillIconButton(
            Some(Symbols::animation),
            "Animate",
            mode == EditorMode::Animate,
            {
                let session = session.clone();
                move || session.borrow_mut().set_mode(EditorMode::Animate)
            },
        ),
        crate::components::PillIconButton(
            Some(Symbols::touch_app),
            "Interact",
            mode == EditorMode::Interact,
            {
                let session = session.clone();
                move || session.borrow_mut().set_mode(EditorMode::Interact)
            },
        ),
    ))
}

pub fn AppTopBar(session: SessionRef) -> View {
    let (dirty, mode, playing, preview_enabled) = {
        let s = session.borrow();
        (s.dirty, s.mode, s.playing, s.machine_preview_enabled)
    };

    let mut actions: Vec<View> = Vec::new();
    let expanded = shell::platform_shell_class() == shell::ShellClass::Expanded;
    let agent = session.clone();
    if expanded {
        actions.push(UndoButton(agent.clone()));
        actions.push(RedoButton(agent.clone()));
        if mode == EditorMode::Animate {
            actions.push(CompactIconAction(
                if playing {
                    Symbols::pause
                } else {
                    Symbols::play_arrow
                },
                if playing { "Pause" } else { "Play" },
                move || toggle_playback(&agent),
            ));
        }
        if mode == EditorMode::Interact {
            actions.push(CompactIconAction(
                if preview_enabled {
                    Symbols::pause
                } else {
                    Symbols::play_arrow
                },
                if preview_enabled {
                    "Stop preview"
                } else {
                    "Play machine"
                },
                {
                    let session = session.clone();
                    move || {
                        let mut s = session.borrow_mut();
                        s.machine_preview_enabled = !s.machine_preview_enabled;
                        s.reset_machine_preview();
                    }
                },
            ));
        }
        if dirty {
            actions.push(CompactIconAction(Symbols::save, "Save", {
                let session = session.clone();
                move || {
                    file::save_document(&session);
                }
            }));
        }
    }

    let bar_height = shell::app_bar_height();
    Box(Modifier::new().fill_max_width().on_globally_positioned({
        let bar_height = bar_height.clone();
        move |r: repose_core::geometry::Rect| {
            if r.h > 0.0 && (r.h - bar_height.get()).abs() > 0.5 {
                bar_height.set(r.h);
                request_frame();
            }
        }
    }))
    .child(CenterAlignedTopAppBar(
        EditorModeSwitch(session.clone()),
        None,
        Some(FileMenu(session.clone())),
        actions,
        TopAppBarConfig::default(),
    ))
}

pub fn FileMenu(session: SessionRef) -> View {
    let state = remember_auto("menu", MenuState::new);

    let trigger = CompactIconAction(Symbols::menu, "File", {
        let state = state.clone();
        move || state.open()
    });

    let item = |text: &'static str, action: Rc<dyn Fn()>| {
        DropdownMenuEntry::Item(DropdownMenuItem {
            text: text.into(),
            leading_icon: None,
            selected_leading_icon: None,
            trailing_icon: None,
            on_click: action,
            enabled: true,
            selected: false,
            role: None,
        })
    };

    let items = vec![
        item("New", {
            let session = session.clone();
            Rc::new(move || file::new_document(&session))
        }),
        item("Open…", {
            let session = session.clone();
            Rc::new(move || file::open_document(&session))
        }),
        item("Save", {
            let session = session.clone();
            Rc::new(move || {
                file::save_document(&session);
            })
        }),
        item("Save As…", {
            let session = session.clone();
            Rc::new(move || {
                file::save_document_as(&session);
            })
        }),
        item("Recover autosave", {
            let session = session.clone();
            Rc::new(move || file::recover_autosave(&session))
        }),
        DropdownMenuEntry::Divider,
        item("Undo", {
            let session = session.clone();
            Rc::new(move || {
                let mut s = session.borrow_mut();
                undo_cmd(&mut s);
                s.bump();
            })
        }),
        item("Redo", {
            let session = session.clone();
            Rc::new(move || {
                let mut s = session.borrow_mut();
                redo_cmd(&mut s);
                s.bump();
            })
        }),
        DropdownMenuEntry::Divider,
        item("Import Lottie…", {
            let session = session.clone();
            Rc::new(move || file::import_lottie(&session))
        }),
        item("Import SVG…", {
            let session = session.clone();
            Rc::new(move || file::import_svg(&session))
        }),
        item("Import Font…", {
            let session = session.clone();
            Rc::new(move || file::import_font(&session))
        }),
        DropdownMenuEntry::Divider,
        item("Export Lottie…", {
            let session = session.clone();
            Rc::new(move || file::export_lottie(&session))
        }),
        item("Export PNG…", {
            let session = session.clone();
            Rc::new(move || file::export_png(&session))
        }),
        item("Export SVG…", {
            let session = session.clone();
            Rc::new(move || file::export_svg(&session))
        }),
    ];

    DropdownMenu(
        state,
        Modifier::new(),
        trigger,
        items,
        DropdownMenuConfig {
            min_width: Dp(220.0),
            max_width: Dp(280.0),
            ..Default::default()
        },
    )
}

fn UndoButton(session: SessionRef) -> View {
    CompactIconAction(Symbols::undo, "Undo", {
        let session = session.clone();
        move || {
            let mut s = session.borrow_mut();
            undo_cmd(&mut s);
            s.bump();
        }
    })
}

fn RedoButton(session: SessionRef) -> View {
    CompactIconAction(Symbols::redo, "Redo", {
        let session = session.clone();
        move || {
            let mut s = session.borrow_mut();
            redo_cmd(&mut s);
            s.bump();
        }
    })
}

pub(crate) fn toggle_playback(session: &SessionRef) {
    let mut s = session.borrow_mut();
    s.playing = !s.playing;
    s.last_tick = Instant::now();
    s.playback.state = if s.playing {
        PlayState::Playing
    } else {
        PlayState::Stopped
    };
    if s.playing {
        let pb = s.playback;
        s.engine.set_timeline_playback(pb);
    }
    request_frame();
}

/// The tool buttons in rail order. Shared by the docked rail and the compact
/// floating palette so both offer the same tool set.
pub fn ToolButtons(session: SessionRef) -> View {
    let selected = session.borrow().active_tool;

    Column(
        Modifier::new()
            .fill_max_width()
            .padding_values(repose_core::PaddingValues {
                left: Dp(12.0),
                right: Dp(12.0),
                top: Dp(12.0),
                bottom: Dp(12.0),
            })
            .gap(Dp(6.0)),
    )
    .child(vec![
        tool(
            session.clone(),
            ToolId::Select,
            Symbols::arrow_selector_tool,
            "Select",
            selected,
        ),
        tool(
            session.clone(),
            ToolId::Transform,
            Symbols::transform,
            "Transform / pivot",
            selected,
        ),
        tool(session.clone(), ToolId::Pen, Symbols::draw, "Pen", selected),
        tool(
            session.clone(),
            ToolId::PathEdit,
            Symbols::edit,
            "Edit path",
            selected,
        ),
        tool(
            session.clone(),
            ToolId::Rect,
            Symbols::rectangle,
            "Rectangle",
            selected,
        ),
        tool(
            session.clone(),
            ToolId::Ellipse,
            Symbols::circle,
            "Ellipse",
            selected,
        ),
        tool(
            session.clone(),
            ToolId::Star,
            Symbols::star,
            "Star",
            selected,
        ),
        tool(
            session.clone(),
            ToolId::Text,
            Symbols::text_fields,
            "Text",
            selected,
        ),
        tool(
            session.clone(),
            ToolId::Fill,
            Symbols::format_color_fill,
            "Fill",
            selected,
        ),
        tool(
            session.clone(),
            ToolId::Gradient,
            Symbols::gradient,
            "Gradient",
            selected,
        ),
        tool(
            session,
            ToolId::Dropper,
            Symbols::colorize,
            "Dropper",
            selected,
        ),
    ])
}

/// Docked tool rail for the medium and expanded shell classes.
///
/// Short windows (a phone in landscape, a split-screen desktop) leave less
/// room than the tool column needs, so the rail scrolls instead of spilling
/// past both ends of the window.
pub fn ToolRail(session: SessionRef) -> View {
    Box(Modifier::new()
        .width(Dp(72.0))
        .fill_max_height()
        .background(theme().surface_container))
    .child(ScrollArea(
        Modifier::new().fill_max_size(),
        remember_scroll_state("tool_rail_scroll"),
        ToolButtons(session),
    ))
}

fn tool(
    session: SessionRef,
    id: ToolId,
    symbol: repose_material::Symbol,
    label: &'static str,
    selected: ToolId,
) -> View {
    ToolAction(symbol, label, selected == id, move || {
        let mut s = session.borrow_mut();
        s.active_tool = id;
        s.revision = s.revision.wrapping_add(1);
        request_frame();
    })
}

pub(crate) fn CompactSwatchButton(session: SessionRef) -> View {
    let (paint, base, stops_frame, is_open) = {
        let s = session.borrow();
        let frame = s.playback.head;
        let stops = match &s.current_paint {
            renamite_model::StylePaint::Gradient(g) => g.stops.value_at(frame),
            renamite_model::StylePaint::Solid { .. } => renamite_model::GradientStops(vec![]),
        };
        (
            s.current_paint.clone(),
            s.current_paint.base_color(),
            stops,
            s.open_picker.is_some(),
        )
    };

    let pressed: Rc<Cell<glam::DVec2>> =
        remember_auto("compact_swatch_pressed", || Cell::new(glam::DVec2::ZERO));

    Box(
        current_paint_chrome(Modifier::new(), &paint, base, &stops_frame, is_open)
            .width(Dp(32.0))
            .height(Dp(32.0))
            .clip_rounded(Dp(8.0))
            .on_pointer_down({
                // The picker anchors on the press, so it opens where the user
                // aimed rather than where the release landed.
                let pressed = pressed.clone();
                move |pe: repose_core::input::PointerEvent| pressed.set(overlay_anchor(&pe))
            })
            .on_click({
                let session = session.clone();
                let pressed = pressed.clone();
                move || {
                    let mut s = session.borrow_mut();
                    if s.open_picker.is_some() {
                        s.close_color_picker();
                    } else {
                        let c = s.current_paint.base_color();
                        s.open_color_picker(PickerTarget::CurrentPaint, c, pressed.get());
                    }
                }
            }),
    )
}

fn current_paint_chrome(
    m: Modifier,
    paint: &renamite_model::StylePaint,
    base: renamite_model::Color,
    stops_frame: &renamite_model::GradientStops,
    is_open: bool,
) -> Modifier {
    use renamite_model::{GradientKind, StylePaint};
    let ring = if is_open {
        theme().primary
    } else {
        theme().outline_variant
    };
    match paint {
        StylePaint::Gradient(g) if matches!(g.kind, GradientKind::Linear) => {
            let fill = repose_core::Brush::Linear {
                start: repose_core::Vec2 { x: 0.0, y: 0.0 },
                end: repose_core::Vec2 { x: 32.0, y: 32.0 },
                start_color: ui_color(stops_frame.sample(0.0)),
                end_color: ui_color(stops_frame.sample(1.0)),
            };
            let ring_brush = if is_open {
                repose_core::Brush::Solid(ring)
            } else {
                fill
            };
            m.background_brush(fill)
                .border_brush(Dp(2.0), ring_brush, Dp(8.0))
        }
        _ => m
            .border(Dp(2.0), ring, Dp(8.0))
            .background(Color::from_rgba(
                (base.r * 255.0) as u8,
                (base.g * 255.0) as u8,
                (base.b * 255.0) as u8,
                (base.a * 255.0) as u8,
            )),
    }
}

fn ui_color(c: renamite_model::Color) -> Color {
    Color::from_rgba(
        (c.r.clamp(0.0, 1.0) * 255.0).round() as u8,
        (c.g.clamp(0.0, 1.0) * 255.0).round() as u8,
        (c.b.clamp(0.0, 1.0) * 255.0).round() as u8,
        (c.a.clamp(0.0, 1.0) * 255.0).round() as u8,
    )
}
