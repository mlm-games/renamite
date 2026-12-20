use repose_core::input::{Key, KeyEvent, KeyEventType, PointerEvent};
use repose_core::{
    AlignItems, Dp, JustifyContent, Modifier, PaddingValues, Vec2, View, remember_auto,
    remember_state_auto, remember_with_key, request_frame, theme,
};
use repose_material::material3::{
    Button, ButtonConfig, Dialog, DialogProperties, DropdownMenu, DropdownMenuConfig,
    DropdownMenuEntry, DropdownMenuItem, DropdownMenuSubmenu, MenuState, NavItem, NavigationBar,
    NavigationBarConfig, NavigationBarDefaults, Scaffold, ScaffoldConfig, Snackbar, SnackbarConfig,
    TextButton,
};
use repose_ui::overlay::{SnackbarController, SnackbarRequest};
use repose_ui::scroll::{ScrollArea, remember_scroll_state};
use repose_ui::{Box, Column, Row, Spacer, Text, TextStyle, ViewExt, ZStack};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use repose_docking::{
    DockArea, DockCallbacks, DockKind, DockNode, DockPanel, DockState, PanelId, SplitDir,
};

use crate::components::{PanelSurface, PillButton};
use crate::panels::{
    AssetsPanel, InteractivityPanel, LayersPanel, PropertiesPanel, TimelinePanel, ViewportPanel,
};
use crate::session::{ContextMenuState, EditorMode, PanelPage, SessionRef};
use crate::symbols::{AppIcon, Symbols};
use renamite_behavior_common::context_menu::MenuEntry;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellClass {
    Expanded,
    Medium,
    Compact,
}

/// Choose the shell layout from the current window size class. The thresholds
/// are the Material 3 adaptive ones; the two largest width classes keep the
/// expanded shell, which already grows to the available width.
pub fn platform_shell_class() -> ShellClass {
    match repose_core::window_size_class().width {
        repose_core::WidthClass::Compact => ShellClass::Compact,
        repose_core::WidthClass::Medium => ShellClass::Medium,
        repose_core::WidthClass::Expanded
        | repose_core::WidthClass::Large
        | repose_core::WidthClass::ExtraLarge => ShellClass::Expanded,
    }
}

pub fn EditorShell(session: SessionRef) -> View {
    let class = platform_shell_class();
    let session_body = session.clone();

    let snackbar = remember_auto("snackbar", SnackbarController::ambient);
    {
        let mut s = session.borrow_mut();
        if s.status.is_some() {
            let message = s.status.take().unwrap_or_default();
            (*snackbar).show(SnackbarRequest {
                message: message.clone(),
                action: None,
                duration_ms: 3500,
                on_finished: None,
                builder: Rc::new(move |dismissing| {
                    Snackbar(
                        message.clone(),
                        None,
                        Modifier::new(),
                        SnackbarConfig::default(),
                        dismissing,
                    )
                }),
            });
        }
    }

    // The start screen replaces the workspace instead of dressing it: a tool rail
    // and side panels around a launcher act on a document that does not exist.
    let welcome = { session_body.borrow().welcome };

    let scaffold = Scaffold(
        move |content_padding| {
            let body = if welcome {
                WelcomeSurface(session_body.clone())
            } else {
                match class {
                    ShellClass::Expanded => ExpandedWorkspace(session_body.clone()),
                    ShellClass::Medium => MediumWorkspace(session_body.clone()),
                    ShellClass::Compact => CompactWorkspace(session_body.clone()),
                }
            };
            Box(Modifier::new()
                .fill_max_size()
                .padding_values(reserved_body_padding(content_padding)))
            .child(body)
        },
        ScaffoldConfig {
            top_bar: Some(crate::AppTopBar(session.clone())),
            // Nothing: the compact nav bar is a child of the body, not of the
            // scaffold's bottom slot. That slot anchors to the window edge, so
            // the navigation-bar inset narrows it from the right instead of
            // lifting it, and the bar ends up under the gesture handle. In the
            // body the same inset is padding, and the bar sits above it.
            bottom_bar: None,
            container_color: theme().surface_container_lowest,
            ..Default::default()
        },
    );

    let confirm = discard_dialog(session.clone());
    let picker = color_picker_overlay(session.clone());
    let menu = context_menu_overlay(session.clone());

    install_global_shortcuts(session.clone());

    let session_keys = session.clone();
    // Track finger-down for the whole app. A touch drag that starts on one
    // surface and slides over another (the compact bottom nav bar into the
    // canvas) arrives at the second surface as a scroll delta, indistinguishable
    // from a wheel. Panels consult this instead of guessing from the delta.
    let touch_keys = session.clone();
    let global_keys = Modifier::new()
        .fill_max_size()
        .on_pointer_down({
            let touch_keys = touch_keys.clone();
            move |pe: PointerEvent| {
                if pe.kind == repose_core::input::PointerKind::Touch {
                    touch_keys.borrow_mut().touch_pressed(pe.id);
                }
            }
        })
        .on_pointer_up({
            let touch_keys = touch_keys.clone();
            move |pe: PointerEvent| {
                if pe.kind == repose_core::input::PointerKind::Touch {
                    touch_keys.borrow_mut().touch_released(pe.id);
                }
            }
        })
        .on_pointer_cancel({
            let touch_keys = touch_keys.clone();
            move |pe: PointerEvent| {
                if pe.kind == repose_core::input::PointerKind::Touch {
                    touch_keys.borrow_mut().touch_released(pe.id);
                }
            }
        })
        .on_key_event(move |ke: KeyEvent| {
            if matches!(ke.key, Key::Space | Key::Enter) {
                if matches!(ke.key, Key::Space) && ke.event_type == KeyEventType::Up {
                    session_keys.borrow_mut().viewport.space_held = false;
                    request_frame();
                }
                return false;
            }
            crate::shortcuts::handle_viewport_key(&session_keys, ke)
        });

    ZStack(global_keys).child((scaffold, picker, menu, confirm))
}

fn dp_max(a: Dp, b: Dp) -> Dp {
    if a > b { a } else { b }
}

/// Height of the shell's top app bar, measured off the bar itself.
///
/// The Scaffold reserves bar space from a signal its own layout pass fills in,
/// which reads as zero on the frames before the bar has been laid out - and
/// nothing schedules the frame that would correct it, so the body can settle
/// underneath the bar with the stage, its HUD and the tool palette all shifted
/// up by the bar's height. Seeding the floor with the M3 small top bar keeps the
/// reservation right from the first frame; the measurement only raises it.
pub fn app_bar_height() -> Rc<Cell<f32>> {
    const SEEDED: f32 = 64.0;
    remember_with_key("shell_app_bar_height", || Cell::new(SEEDED))
}

/// Scaffold insets, with the top bar's height guaranteed to be reserved.
fn reserved_body_padding(content_padding: PaddingValues) -> PaddingValues {
    let insets = repose_core::locals::window_insets();
    let bar_top = repose_core::Px(insets.top).to_dp() + Dp(app_bar_height().get());
    PaddingValues {
        top: dp_max(content_padding.top, bar_top),
        ..content_padding
    }
}

fn install_global_shortcuts(session: SessionRef) {
    use repose_core::input::Modifiers;
    use repose_core::shortcuts::{Action, ShortcutMap};
    use repose_core::{Dispose, scoped_effect};

    let cmd = Modifiers {
        command: true,
        ctrl: !cfg!(target_os = "macos"),
        ..Modifiers::default()
    };
    let cmd_shift = Modifiers {
        command: true,
        shift: true,
        ctrl: !cfg!(target_os = "macos"),
        ..Modifiers::default()
    };
    let mut map = ShortcutMap::new();
    map.insert(Key::Character('z'), cmd, Action::Undo);
    map.insert(Key::Character('z'), cmd_shift, Action::Redo);
    map.insert(
        Key::Character('y'),
        cmd,
        Action::Custom("renamite.redo".into()),
    );
    map.insert(Key::Character('c'), cmd, Action::Copy);
    map.insert(Key::Character('x'), cmd, Action::Cut);
    map.insert(Key::Character('v'), cmd, Action::Paste);
    map.insert(
        Key::Character('v'),
        Modifiers { shift: true, ..cmd },
        Action::Custom("renamite.paste-style".into()),
    );
    map.insert(
        Key::Character('v'),
        Modifiers { alt: true, ..cmd },
        Action::Custom("renamite.paste-in-place".into()),
    );
    map.insert(
        Key::Character('d'),
        cmd,
        Action::Custom("renamite.duplicate".into()),
    );
    map.insert(
        Key::Character('g'),
        cmd,
        Action::Custom("renamite.group".into()),
    );
    map.insert(
        Key::Character('g'),
        cmd_shift,
        Action::Custom("renamite.ungroup".into()),
    );
    map.insert(
        Key::Character('u'),
        cmd,
        Action::Custom("renamite.ungroup".into()),
    );
    map.insert(
        Key::Character('c'),
        Modifiers { alt: true, ..cmd },
        Action::Custom("renamite.stroke-to-path".into()),
    );
    map.insert(
        Key::Character('c'),
        cmd_shift,
        Action::Custom("renamite.convert-to-path".into()),
    );
    map.insert(
        Key::Character('k'),
        cmd,
        Action::Custom("renamite.combine".into()),
    );
    map.insert(
        Key::Character('k'),
        cmd_shift,
        Action::Custom("renamite.break-apart".into()),
    );
    map.insert(
        Key::Character('l'),
        cmd,
        Action::Custom("renamite.simplify".into()),
    );
    map.insert(
        Key::Character('h'),
        cmd,
        Action::Custom("renamite.flip-h".into()),
    );
    map.insert(Key::Character('a'), cmd, Action::SelectAll);
    map.insert(Key::Character('s'), cmd, Action::Save);
    map.insert(
        Key::Character('%'),
        Modifiers::default(),
        Action::Custom("renamite.toggle-snap".into()),
    );
    map.insert(
        Key::Delete,
        Modifiers::default(),
        Action::Custom("renamite.delete".into()),
    );
    map.insert(
        Key::Backspace,
        Modifiers::default(),
        Action::Custom("renamite.delete".into()),
    );

    scoped_effect(move || {
        let map_scope = repose_core::shortcuts::InstallShortcutMap(map.clone());
        let handler_session = session.clone();
        let handler_scope =
            repose_core::shortcuts::InstallShortcutHandler(std::rc::Rc::new(move |action| {
                crate::shortcuts::handle_global_action(&handler_session, action)
            }));
        Dispose::new(move || {
            map_scope.run();
            handler_scope.run();
        })
    });
}

fn context_menu_overlay(session: SessionRef) -> View {
    let state = remember_auto("menu", MenuState::new);
    // Keep the last menu composed after it closes.
    //
    // `DropdownMenu` ties its overlay entry to a remembered `OverlayGuard` and
    // releases it from an `else` branch, so unmounting the component used to
    // strand the entry (menu plus its full-screen scrim). Repose 0.31.1 fixes
    // the leak at the root - the keyed-slot GC is per key now, so an unread
    // guard gets collected and drops itself. Staying mounted is still worth it:
    // it lets `DropdownMenu` advance its exit animation, which it can only do
    // while composed. Drop this once overlay entries reconcile per frame;
    // bottom_sheet, dialog, search_bar and tooltip share the same pattern.
    let last_menu = remember_state_auto("last_menu", || None::<ContextMenuState>);
    let (live, seq) = {
        let s = session.borrow();
        (s.context_menu.clone(), s.context_menu_seq)
    };
    let (menu, is_live) = match live {
        Some(menu) => {
            *last_menu.borrow_mut() = Some(menu.clone());
            (menu, true)
        }
        None => match last_menu.borrow().clone() {
            Some(menu) => (menu, false),
            None => return ZStack(Modifier::new()),
        },
    };
    // Fire `open_at` once per open *request*, keyed on the session's monotonic
    // counter. Neither of the obvious alternatives works: a content hash cannot
    // tell two opens at the same spot apart, and `context_menu.is_some()` never
    // goes false when the menu was dismissed by the click-away scrim, a
    // disabled entry, or the submenu back button - those only touch MenuState.
    let anchor = Vec2 {
        x: menu.screen_pos.x as f32,
        y: menu.screen_pos.y as f32,
    };
    let last_seq = remember_auto("open_seq", || Cell::new(None::<u64>));
    if is_live && last_seq.get() != Some(seq) {
        last_seq.set(Some(seq));
        state.open_at(anchor);
    }
    // Dismissals that only reach the `MenuState` (click-away scrim, disabled
    // entry, submenu back) leave the session thinking a menu is open. Reconcile
    // after any `open_at` above. Repose exposes no scrim-dismiss callback, so
    // this is the hook.
    if is_live {
        session
            .borrow_mut()
            .sync_context_menu_visibility(state.is_open());
    }

    DropdownMenu(
        state.clone(),
        Modifier::new(),
        Box(Modifier::new()),
        menu.entries
            .iter()
            .map(|e| context_menu_entry(session.clone(), state.clone(), e))
            .collect(),
        DropdownMenuConfig {
            min_width: Dp(220.0),
            max_width: Dp(280.0),
            ..Default::default()
        },
    )
}

fn context_menu_entry(
    session: SessionRef,
    state: Rc<MenuState>,
    entry: &MenuEntry,
) -> DropdownMenuEntry {
    match entry {
        MenuEntry::Separator => DropdownMenuEntry::Divider,
        MenuEntry::Action {
            id, label, enabled, ..
        } => {
            let action = id.clone();
            let en = *enabled;
            let session = session.clone();
            let state = state.clone();
            let mut item = DropdownMenuItem::new(*label, move || {
                state.dismiss();
                if en {
                    session.borrow_mut().run_menu_action(action.clone());
                }
            });
            if !en {
                item = item.disabled();
            }
            DropdownMenuEntry::Item(item)
        }
        MenuEntry::Submenu { label, children } => {
            let nested = children
                .iter()
                .map(|e| context_menu_entry(session.clone(), state.clone(), e))
                .collect();
            let mut sub = DropdownMenuSubmenu::new(*label, nested);
            if children
                .iter()
                .filter_map(|e| match e {
                    MenuEntry::Action { enabled, .. } => Some(*enabled),
                    _ => None,
                })
                .all(|en| !en)
            {
                sub = sub.disabled();
            }
            DropdownMenuEntry::Submenu(sub)
        }
    }
}

/// Transparent-to-closem modal layer containing the color picker popover,
/// anchored to the swatch that opened it (clamped to the window edges).
fn color_picker_overlay(session: SessionRef) -> View {
    let Some(picker) = session.borrow().open_picker.clone() else {
        return ZStack(Modifier::new());
    };
    let swatches = session.borrow().swatches.colors.clone();
    let (x, y) = picker_placement(picker.anchor);

    let session_close = session.clone();
    let session_change = session.clone();
    let session_commit = session.clone();
    let session_add = session.clone();
    let session_done = session.clone();

    ZStack(Modifier::new().fill_max_size()).child((
        // Transparent close layer: click anywhere outside the picker to
        // dismiss (cancels). Not a modal scrim - the editor stays visible.
        Box(Modifier::new().fill_max_size().on_click(move || {
            session_close.borrow_mut().close_color_picker();
        })),
        Box(Modifier::new()
            .absolute()
            .offset_left(Dp(x))
            .offset_top(Dp(y)))
        .child(crate::color_picker::ColorPicker(
            picker.state.clone(),
            swatches,
            Rc::new(move |c| {
                session_change.borrow_mut().apply_picker_change(c);
            }),
            Rc::new(move |c| {
                session_commit.borrow_mut().commit_picker_color(c);
            }),
            Rc::new(move |c| {
                session_add.borrow_mut().add_swatch(c);
            }),
            Rc::new(move || {
                session_done.borrow_mut().finish_color_picker();
            }),
        )),
    ))
}

/// Clamp a picker popover near its anchor: prefer below the swatch, flip above
/// when there is no room, then clamp inside the window with a small margin.
fn picker_placement(anchor: glam::DVec2) -> (f32, f32) {
    const W: f32 = 224.0;
    const H: f32 = 416.0;
    const M: f32 = 8.0;
    let vw = repose_core::get_window_container_width().max(1.0);
    let vh = repose_core::get_window_container_height().max(1.0);
    let mut x = anchor.x as f32 + 8.0;
    let mut y = anchor.y as f32 + 8.0;
    if y + H > vh - M {
        y = anchor.y as f32 - H - 8.0;
    }
    x = x.clamp(M, (vw - W - M).max(M));
    y = y.clamp(M, (vh - H - M).max(M));
    (x, y)
}

fn discard_dialog(session: SessionRef) -> View {
    let state = session.borrow().confirm_dialog.clone();
    let label = theme().typography.label_large;

    let content = Column(Modifier::new().padding_values(PaddingValues {
        left: Dp(24.0),
        right: Dp(24.0),
        top: Dp(24.0),
        bottom: Dp(24.0),
    }))
    .child((
        Text("Unsaved changes").size(theme().typography.title_large),
        Box(Modifier::new().height(Dp(12.0))),
        Text("Save changes to your project before continuing?")
            .size(theme().typography.body_medium)
            .color(theme().on_surface_variant),
        Spacer(),
        Row(Modifier::new()
            .gap(Dp(8.0))
            .justify_content(JustifyContent::END))
        .child((
            TextButton(
                Modifier::new(),
                {
                    let session = session.clone();
                    move || crate::file::discard_cancel(&session)
                },
                ButtonConfig::default(),
                || Text("Cancel").size(label),
            ),
            TextButton(
                Modifier::new(),
                {
                    let session = session.clone();
                    move || crate::file::discard_discard(&session)
                },
                ButtonConfig::default(),
                || Text("Discard").size(label),
            ),
            Button(
                Modifier::new(),
                {
                    let session = session.clone();
                    move || crate::file::discard_save(&session)
                },
                ButtonConfig::default(),
                || Text("Save").size(label),
            ),
        )),
    ));

    let dismiss_session = session.clone();
    let dismiss_state = state.clone();
    let properties = DialogProperties {
        on_dismiss_request: Some(Rc::new(move || {
            dismiss_session.borrow_mut().clear_pending_intent();
            dismiss_state.dismiss();
        })),
        ..DialogProperties::default()
    };

    Dialog(state, Modifier::new(), properties, content)
}

fn ExpandedWorkspace(session: SessionRef) -> View {
    // Read the mode out of the session before building the tree a `borrow()`
    let mode = session.borrow().mode;
    Row(Modifier::new()
        .fill_max_size()
        .padding(Dp(8.0))
        .gap(Dp(8.0)))
    .child((
        crate::ToolRail(session.clone()),
        Box(Modifier::new().weight(1.0).fill_max_height())
            .child(DockWorkspace(session.clone(), mode)),
    ))
}

/// Panel ids for the dockable workspace. Stable so per-mode default layouts
/// reference the same panels across sessions.
const PANEL_VIEWPORT: PanelId = 1;
const PANEL_LAYERS: PanelId = 2;
const PANEL_PROPERTIES: PanelId = 3;
const PANEL_ASSETS: PanelId = 4;
const PANEL_TIMELINE: PanelId = 5;
const PANEL_INTERACT: PanelId = 6;

/// Default dock tree per editor mode: a left rail grouping Layers + Assets for
/// design (Timeline for animate), a big center canvas, and Properties on the
/// right - matching the prior fixed Expanded layout, but now resizable.
fn default_dock_state(mode: EditorMode) -> DockState {
    let root = match mode {
        EditorMode::Design => DockNode {
            id: 1,
            kind: DockKind::Split {
                dir: SplitDir::Horizontal,
                ratio: 0.22,
                a: Box::new(DockNode {
                    id: 11,
                    kind: DockKind::Split {
                        dir: SplitDir::Vertical,
                        ratio: 0.72,
                        a: Box::new(tabs_node(101, PANEL_LAYERS)),
                        b: Box::new(tabs_node(102, PANEL_ASSETS)),
                    },
                }),
                b: Box::new(DockNode {
                    id: 12,
                    kind: DockKind::Split {
                        dir: SplitDir::Horizontal,
                        ratio: 0.78,
                        a: Box::new(tabs_node(121, PANEL_VIEWPORT)),
                        b: Box::new(tabs_node(122, PANEL_PROPERTIES)),
                    },
                }),
            },
        },
        EditorMode::Animate => DockNode {
            id: 2,
            kind: DockKind::Split {
                dir: SplitDir::Horizontal,
                ratio: 0.2,
                a: Box::new(tabs_node(21, PANEL_LAYERS)),
                b: Box::new(DockNode {
                    id: 22,
                    kind: DockKind::Split {
                        dir: SplitDir::Horizontal,
                        ratio: 0.8,
                        a: Box::new(DockNode {
                            id: 23,
                            kind: DockKind::Split {
                                dir: SplitDir::Vertical,
                                ratio: 0.72,
                                a: Box::new(tabs_node(231, PANEL_VIEWPORT)),
                                b: Box::new(tabs_node(232, PANEL_TIMELINE)),
                            },
                        }),
                        b: Box::new(tabs_node(24, PANEL_PROPERTIES)),
                    },
                }),
            },
        },
        EditorMode::Interact => DockNode {
            id: 3,
            kind: DockKind::Split {
                dir: SplitDir::Horizontal,
                ratio: 0.24,
                a: Box::new(DockNode {
                    id: 31,
                    kind: DockKind::Split {
                        dir: SplitDir::Vertical,
                        ratio: 0.55,
                        a: Box::new(tabs_node(311, PANEL_INTERACT)),
                        b: Box::new(tabs_node(312, PANEL_LAYERS)),
                    },
                }),
                b: Box::new(DockNode {
                    id: 32,
                    kind: DockKind::Split {
                        dir: SplitDir::Horizontal,
                        ratio: 0.78,
                        a: Box::new(tabs_node(321, PANEL_VIEWPORT)),
                        b: Box::new(tabs_node(322, PANEL_PROPERTIES)),
                    },
                }),
            },
        },
    };
    DockState::from_root(root, 999)
}

fn tabs_node(id: u64, panel: PanelId) -> DockNode {
    DockNode {
        id,
        kind: DockKind::Tabs {
            tabs: vec![panel],
            active: Some(panel),
        },
    }
}

/// Build the dock panels available for a mode. Panels carry their own header
/// chrome (titles/toolbars), so the dock registry only tags them by id/title.
fn dock_panels(mode: EditorMode, session: SessionRef) -> Vec<DockPanel> {
    let mut panels = vec![
        DockPanel {
            id: PANEL_VIEWPORT,
            title: "Canvas".into(),
            icon: Some(Symbols::draw.codepoint),
            content: Rc::new({
                let session = session.clone();
                move || ViewportPanel(session.clone())
            }),
        },
        DockPanel {
            id: PANEL_LAYERS,
            title: "Layers".into(),
            icon: Some(Symbols::layers.codepoint),
            content: Rc::new({
                let session = session.clone();
                move || PanelSurface(LayersPanel(session.clone()))
            }),
        },
        DockPanel {
            id: PANEL_PROPERTIES,
            title: "Properties".into(),
            icon: Some(Symbols::tune.codepoint),
            content: Rc::new({
                let session = session.clone();
                move || PanelSurface(PropertiesPanel(session.clone()))
            }),
        },
    ];
    match mode {
        EditorMode::Design => panels.push(DockPanel {
            id: PANEL_ASSETS,
            title: "Assets".into(),
            icon: Some(Symbols::folder_open.codepoint),
            content: Rc::new({
                let session = session.clone();
                move || PanelSurface(AssetsPanel(session.clone()))
            }),
        }),
        EditorMode::Animate => panels.push(DockPanel {
            id: PANEL_TIMELINE,
            title: "Timeline".into(),
            icon: Some(Symbols::view_timeline.codepoint),
            content: Rc::new({
                let session = session.clone();
                move || PanelSurface(TimelinePanel(session.clone()))
            }),
        }),
        EditorMode::Interact => panels.push(DockPanel {
            id: PANEL_INTERACT,
            title: "Interactivity".into(),
            icon: Some(Symbols::touch_app.codepoint),
            content: Rc::new({
                let session = session.clone();
                move || PanelSurface(InteractivityPanel(session.clone()))
            }),
        }),
    }
    panels
}

fn dock_key(mode: EditorMode) -> &'static str {
    match mode {
        EditorMode::Design => "dock_design",
        EditorMode::Animate => "dock_animate",
        EditorMode::Interact => "dock_interact",
    }
}

fn DockWorkspace(session: SessionRef, mode: EditorMode) -> View {
    let key = dock_key(mode);
    let state = remember_with_key(key, || Rc::new(RefCell::new(default_dock_state(mode))));
    let panels = dock_panels(mode, session.clone());

    DockArea(
        key,
        Modifier::new().fill_max_size(),
        (*state).clone(),
        panels,
        DockCallbacks {
            on_popout: None,
            on_close: None,
        },
    )
}

/// The side panel shown while on the Canvas page (Layers, so a single-panel
/// medium layout still has an obvious left nav surface).
fn effective_side_page(page: PanelPage) -> PanelPage {
    match page {
        PanelPage::Canvas => PanelPage::Layers,
        other => other,
    }
}

fn MediumSideTabs(session: SessionRef) -> View {
    let (mode, current) = {
        let s = session.borrow();
        (s.mode, effective_side_page(s.active_page))
    };
    let tabs = medium_nav_pages(mode);
    let current_id = tabs
        .iter()
        .position(|&p| p == current)
        .map(|i| tabs[i])
        .unwrap_or(tabs[0]);

    Row(Modifier::new()
        .fill_max_width()
        .padding(Dp(8.0))
        .gap(Dp(6.0)))
    .child(
        tabs.iter()
            .enumerate()
            .map(|(i, &page)| {
                let label = page_label(page);
                PillButton(label, tabs[i] == current_id, {
                    let session = session.clone();
                    move || session.borrow_mut().set_active_page(page)
                })
            })
            .collect::<Vec<_>>(),
    )
}

fn MediumWorkspace(session: SessionRef) -> View {
    Row(Modifier::new()
        .fill_max_size()
        .padding(Dp(8.0))
        .gap(Dp(8.0)))
    .child((
        crate::ToolRail(session.clone()),
        Box(Modifier::new().weight(1.0).fill_max_height())
            .child(PanelSurface(ViewportPanel(session.clone()))),
        Box(Modifier::new().width(Dp(320.0)).fill_max_height()).child(PanelSurface(
            Column(Modifier::new().fill_max_size()).child((
                MediumSideTabs(session.clone()),
                Box(Modifier::new().weight(1.0).fill_max_width()).child(active_side_panel(session)),
            )),
        )),
    ))
}

fn CompactWorkspace(session: SessionRef) -> View {
    let page = session.borrow().active_page;
    let page_view = match page {
        PanelPage::Canvas => CompactCanvas(session.clone()),
        PanelPage::Layers => LayersPanel(session.clone()),
        PanelPage::Timeline => TimelinePanel(session.clone()),
        PanelPage::Inspect => PropertiesPanel(session.clone()),
        PanelPage::Assets => AssetsPanel(session.clone()),
        PanelPage::Interact => InteractivityPanel(session.clone()),
    };
    Column(Modifier::new().fill_max_size()).child((
        Box(Modifier::new().weight(1.0).fill_max_width()).child(page_view),
        BottomNavigation(session),
    ))
}

fn CompactCanvas(session: SessionRef) -> View {
    ZStack(Modifier::new().fill_max_size())
        .child((ViewportPanel(session.clone()), CompactToolPalette(session)))
}

/// Floating tool palette for the compact canvas (the docked rail is dropped on
/// phones, so the tools move on top of the stage instead).
///
/// It spans the stage vertically and clips rather than growing past it: an
/// absolute box only gets a height from its offsets, and bottom-anchoring a
/// content-sized box pushed the palette off the bottom of a short window.
///
/// The width is load-bearing, and so is leaving `right` unset: taffy derives an
/// axis size from its insets whenever the size is auto, so offsetting both
/// sides stretched the palette across the whole stage. Only the vertical axis
/// is inset-constrained here.
///
/// The bottom inset clears the floating viewport controls, which are wide
/// enough on a phone to reach under the strip; they own that corner.
fn CompactToolPalette(session: SessionRef) -> View {
    let bottom = 12.0 + crate::panels::viewport::controls_bottom_clearance().get();
    Box(Modifier::new()
        .absolute()
        .width(Dp(72.0))
        .offset_left(Dp(12.0))
        .offset_top(Dp(12.0))
        .offset_bottom(Dp(bottom))
        .background(theme().surface_container_high)
        .clip_rounded(Dp(12.0))
        .border(Dp(1.0), theme().outline_variant, Dp(12.0)))
    .child(ScrollArea(
        Modifier::new().fill_max_size(),
        remember_scroll_state("compact_tool_palette_scroll"),
        crate::ToolButtons(session),
    ))
}

/// Start screen shown while no document has been opened: quick-start actions
/// plus template cards. It stands in for the whole workspace, so none of the
/// editor chrome is composed behind it.
pub fn WelcomeSurface(session: SessionRef) -> View {
    let th = theme();
    let surface_w = remember_auto("welcome_w", || Cell::new(0.0f32));

    let available = welcome_available_width(surface_w.get());
    let content_w = (available - 48.0).max(0.0);

    let cols = launcher_cols(content_w);
    let card_w = launcher_card_width(content_w, cols);
    let tile_cols = launcher_tile_cols(content_w);
    let tile_w = launcher_tile_width(content_w, tile_cols);

    let cards: Vec<View> = renamite_examples::templates()
        .iter()
        .map(|t| TemplateCard(session.clone(), t, card_w))
        .collect();
    let rows: Vec<View> = cards
        .chunks(cols)
        .map(|chunk| Row(Modifier::new().gap(Dp(12.0))).child(chunk.to_vec()))
        .collect();

    let tiles: Vec<View> = vec![
        LauncherTile("New", "Create a fresh project", tile_w, {
            let session = session.clone();
            move || crate::file::new_document(&session)
        }),
        LauncherTile("Open", "Open .ren / .renb", tile_w, {
            let session = session.clone();
            move || crate::file::open_document(&session)
        }),
        LauncherTile("Import Lottie", "Bring in JSON animation", tile_w, {
            let session = session.clone();
            move || crate::file::import_lottie(&session)
        }),
        LauncherTile("Import SVG", "Bring in vector artwork", tile_w, {
            let session = session.clone();
            move || crate::file::import_svg(&session)
        }),
    ];
    let tile_rows: Vec<View> = tiles
        .chunks(tile_cols)
        .map(|chunk| Row(Modifier::new().gap(Dp(12.0))).child(chunk.to_vec()))
        .collect();

    Column(
        Modifier::new()
            .fill_max_size()
            .padding(Dp(24.0))
            .gap(Dp(20.0))
            .justify_content(JustifyContent::CENTER)
            .align_items(AlignItems::CENTER)
            .on_size_changed({
                let surface_w = surface_w.clone();
                move |size: repose_core::Vec2| {
                    let w = size.x;
                    if (surface_w.get() - w).abs() > 0.5 {
                        surface_w.set(w);
                        request_frame();
                    }
                }
            }),
    )
    .child(
        Text("Start a Renamite project")
            .size(th.typography.headline_small)
            .color(th.on_surface),
    )
    .child(
        Text("Open an existing file, import artwork, or start from a motion template.")
            .size(th.typography.body_medium)
            .color(th.on_surface_variant),
    )
    .child(Column(Modifier::new().gap(Dp(12.0))).child(tile_rows))
    .child(ScrollArea(
        Modifier::new().fill_max_size(),
        remember_scroll_state("welcome_scroll"),
        Column(
            Modifier::new()
                .fill_max_width()
                .gap(Dp(12.0))
                .align_items(AlignItems::CENTER),
        )
        .child(
            Text("Templates")
                .size(th.typography.title_medium)
                .color(th.on_surface),
        )
        .child(Column(Modifier::new().gap(Dp(12.0))).child(rows)),
    ))
    .child(
        Text("Or dismiss to a blank canvas")
            .size(th.typography.label_medium)
            .color(th.primary)
            .modifier(Modifier::new().on_click({
                let session = session.clone();
                move || {
                    let mut s = session.borrow_mut();
                    s.welcome = false;
                    s.revision = s.revision.wrapping_add(1);
                    request_frame();
                }
            })),
    )
}

fn welcome_available_width(measured: f32) -> f64 {
    if measured > 0.0 {
        return measured as f64;
    }
    repose_core::get_window_container_width() as f64
}

fn launcher_cols(content_w: f64) -> usize {
    ((content_w / 272.0).floor() as usize).clamp(1, 4)
}

fn launcher_card_width(content_w: f64, cols: usize) -> f32 {
    let w = (content_w - (cols as f64 - 1.0) * 12.0) / cols as f64;
    w.clamp(120.0, 260.0) as f32
}

fn launcher_tile_cols(content_w: f64) -> usize {
    ((content_w / 192.0).floor() as usize).clamp(1, 4)
}

fn launcher_tile_width(content_w: f64, cols: usize) -> f32 {
    let w = (content_w - (cols as f64 - 1.0) * 12.0) / cols as f64;
    w.clamp(140.0, 180.0) as f32
}

fn LauncherTile(
    title: &'static str,
    subtitle: &'static str,
    width: f32,
    on_click: impl Fn() + 'static,
) -> View {
    let th = theme();
    Box(Modifier::new()
        .width(Dp(width))
        .padding(Dp(14.0))
        .background(th.surface_container_high)
        .clip_rounded(Dp(12.0))
        .on_click(on_click))
    .child(
        Column(Modifier::new().gap(Dp(6.0))).child((
            Text(title)
                .size(th.typography.title_small)
                .color(th.on_surface),
            Text(subtitle)
                .size(th.typography.body_small)
                .color(th.on_surface_variant),
        )),
    )
}

fn TemplateCard(
    session: SessionRef,
    template: &'static renamite_examples::TemplateInfo,
    width: f32,
) -> View {
    let th = theme();
    Box(Modifier::new()
        .width(Dp(width))
        .padding(Dp(14.0))
        .background(th.surface_container_high)
        .clip_rounded(Dp(10.0))
        .on_click({
            let session = session.clone();
            let id = template.id;
            move || {
                let file = renamite_examples::build_template(id);
                let mut s = session.borrow_mut();
                s.replace_file(file);
                s.welcome = false;
                s.current_path = None;
                s.mark_dirty();
                s.status = Some(format!("Created from \"{}\"", id.display_name()));
            }
        }))
    .child(
        Column(Modifier::new().gap(Dp(6.0))).child((
            Text(template.name)
                .size(th.typography.title_small)
                .color(th.on_surface),
            Text(template.description)
                .size(th.typography.body_small)
                .color(th.on_surface_variant),
        )),
    )
}

fn active_side_panel(session: SessionRef) -> View {
    let page = session.borrow().active_page;
    match page {
        PanelPage::Layers => LayersPanel(session),
        PanelPage::Timeline => TimelinePanel(session),
        PanelPage::Inspect => PropertiesPanel(session),
        PanelPage::Canvas => LayersPanel(session),
        PanelPage::Assets => AssetsPanel(session),
        PanelPage::Interact => InteractivityPanel(session),
    }
}

fn BottomNavigation(session: SessionRef) -> View {
    let (mode, active_page) = {
        let s = session.borrow();
        (s.mode, s.active_page)
    };
    let pages = compact_nav_pages(mode);
    // Selection is position-based, not `page as usize`: `Interact` no longer
    // overruns the nav item list, and the nav changes meaningfully per mode.
    let selected = pages
        .iter()
        .position(|&p| p == active_page)
        .unwrap_or(0)
        .min(pages.len().saturating_sub(1));

    NavigationBar(
        selected,
        pages
            .iter()
            .map(|&page| nav_item(session.clone(), page, page_symbol(page), page_label(page)))
            .collect(),
        NavigationBarConfig {
            // The bar fills its parent, which as a column child would stretch it
            // over the page; pin it to the M3 bar height instead.
            modifier: Modifier::new().height(NavigationBarDefaults::HEIGHT),
            ..Default::default()
        },
    )
}

/// Compact bottom-nav page order per mode, so editing, animating, and logic
/// work each surface only the destinations that matter for that mode.
fn compact_nav_pages(mode: EditorMode) -> Vec<PanelPage> {
    match mode {
        EditorMode::Design => vec![
            PanelPage::Canvas,
            PanelPage::Layers,
            PanelPage::Inspect,
            PanelPage::Assets,
        ],
        EditorMode::Animate => vec![
            PanelPage::Canvas,
            PanelPage::Timeline,
            PanelPage::Inspect,
            PanelPage::Layers,
        ],
        EditorMode::Interact => vec![
            PanelPage::Canvas,
            PanelPage::Interact,
            PanelPage::Layers,
            PanelPage::Inspect,
        ],
    }
}

/// The tabbed side rail (medium) also list only the pages that matter per mode.
fn medium_nav_pages(mode: EditorMode) -> Vec<PanelPage> {
    match mode {
        EditorMode::Design => vec![PanelPage::Layers, PanelPage::Inspect, PanelPage::Assets],
        EditorMode::Animate => vec![PanelPage::Timeline, PanelPage::Layers, PanelPage::Inspect],
        EditorMode::Interact => vec![PanelPage::Interact, PanelPage::Layers, PanelPage::Inspect],
    }
}

fn page_label(page: PanelPage) -> &'static str {
    match page {
        PanelPage::Canvas => "Canvas",
        PanelPage::Layers => "Layers",
        PanelPage::Timeline => "Timeline",
        PanelPage::Inspect => "Inspect",
        PanelPage::Assets => "Assets",
        PanelPage::Interact => "Logic",
    }
}

fn page_symbol(page: PanelPage) -> repose_material::Symbol {
    match page {
        PanelPage::Canvas => Symbols::edit,
        PanelPage::Layers => Symbols::layers,
        PanelPage::Timeline => Symbols::play_arrow,
        PanelPage::Inspect => Symbols::settings,
        PanelPage::Assets => Symbols::folder_open,
        PanelPage::Interact => Symbols::account_tree,
    }
}

fn nav_item(
    session: SessionRef,
    page: PanelPage,
    symbol: repose_material::Symbol,
    label: &'static str,
) -> NavItem {
    NavItem::new(AppIcon(symbol, 24.0), label, move || {
        session.borrow_mut().set_active_page(page);
    })
}
