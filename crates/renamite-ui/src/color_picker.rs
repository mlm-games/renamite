//! A self-contained HSV color picker: saturation/value square, hue strip,
//! alpha strip, hex text entry, and a recent-swatches row. Pure math lives in
//! `renamite_behavior_common::color`; this file only wires pointer events and
//! draws.

use renamite_behavior_common::color::{Hsv, hsv_to_rgb, parse_hex, rgb_to_hsv, to_hex};
use renamite_model::Color as ModelColor;
use repose_canvas::{Canvas, DrawScope};
use repose_core::geometry::Rect;
use repose_core::input::PointerEvent;
use repose_core::{AlignItems, Color, Dp, Modifier, Px, Vec2, View, theme};
use repose_material::material3::{Button, ButtonConfig, TextField, TextFieldConfig};
use repose_ui::{Box, Column, Row, Text, TextStyle, ViewExt};
use std::cell::RefCell;
use std::rc::Rc;

const SV_SIZE: f32 = 180.0;
const STRIP_H: f32 = 16.0;
const STRIP_GAP: f32 = 8.0;

/// Local editing state for one open picker instance. Kept outside the session
/// history because it is pure view/editing state for whichever popover is
/// open; the caller stores it in the session's `OpenPicker`.
#[derive(Clone)]
pub struct PickerState {
    pub hsv: Hsv,
    pub alpha: f64,
    pub hex_draft: String,
    pub hex_error: bool,
    /// Which strip is mid-drag (persisted so it survives frame rebuilds).
    dragging_sv: bool,
    dragging_hue: bool,
    dragging_alpha: bool,
}

impl PickerState {
    pub fn from_color(c: ModelColor) -> Self {
        let hsv = rgb_to_hsv(c);
        Self {
            hsv,
            alpha: c.a,
            hex_draft: to_hex(c, false),
            hex_error: false,
            dragging_sv: false,
            dragging_hue: false,
            dragging_alpha: false,
        }
    }

    pub fn color(&self) -> ModelColor {
        hsv_to_rgb(self.hsv, self.alpha)
    }

    fn sync_hex(&mut self) {
        self.hex_draft = to_hex(self.color(), false);
        self.hex_error = false;
    }

    fn set_color(&mut self, c: ModelColor) {
        self.hsv = rgb_to_hsv(c);
        self.alpha = c.a;
        self.sync_hex();
    }
}

/// Renders the picker and calls `on_change` live while dragging, `on_commit`
/// once per gesture end (drag release / swatch click) so the caller can wrap
/// history transactions correctly.
#[allow(clippy::type_complexity)]
pub fn ColorPicker(
    state: std::rc::Rc<std::cell::RefCell<PickerState>>,
    swatches: Vec<ModelColor>,
    on_change: Rc<dyn Fn(ModelColor)>,
    on_commit: Rc<dyn Fn(ModelColor)>,
    on_add_swatch: Rc<dyn Fn(ModelColor)>,
    on_done: Rc<dyn Fn()>,
) -> View {
    Column(
        Modifier::new()
            .gap(Dp(STRIP_GAP))
            .padding(Dp(12.0))
            .background(theme().surface_container_high)
            .clip_rounded(Dp(12.0)),
    )
    .child((
        sv_square(state.clone(), on_change.clone(), on_commit.clone()),
        hue_strip(state.clone(), on_change.clone(), on_commit.clone()),
        alpha_strip(state.clone(), on_change.clone(), on_commit.clone()),
        hex_row(state.clone(), on_change.clone(), on_commit.clone()),
        swatch_row(state, swatches, on_change, on_commit, on_add_swatch),
        Button(
            Modifier::new().fill_max_width(),
            move || on_done(),
            ButtonConfig::default(),
            || Text("Done"),
        ),
    ))
}

fn sv_square(
    state: Rc<RefCell<PickerState>>,
    on_change: Rc<dyn Fn(ModelColor)>,
    on_commit: Rc<dyn Fn(ModelColor)>,
) -> View {
    use std::cell::Cell;
    let size_px = Rc::new(Cell::new(Vec2 {
        x: repose_core::dp_to_px(Dp(SV_SIZE)).0,
        y: repose_core::dp_to_px(Dp(SV_SIZE)).0,
    }));
    let update = {
        let state = state.clone();
        let on_change = on_change.clone();
        let size_px = size_px.clone();
        move |pe: &PointerEvent| {
            let sz = size_px.get();
            let w = sz.x.max(1.0);
            let h = sz.y.max(1.0);
            let x = (pe.position.x / w).clamp(0.0, 1.0) as f64;
            let y = (1.0 - pe.position.y / h).clamp(0.0, 1.0) as f64;
            let mut s = state.borrow_mut();
            s.hsv.s = x;
            s.hsv.v = y;
            s.sync_hex();
            on_change(s.color());
        }
    };

    Canvas(
        Modifier::new()
            .width(Dp(SV_SIZE))
            .height(Dp(SV_SIZE))
            .clip_rounded(Dp(8.0))
            .on_size_changed({
                let size_px = size_px.clone();
                move |size: Vec2| {
                    if size.x > 0.0 && size.y > 0.0 {
                        size_px.set(size);
                    }
                }
            })
            .on_pointer_down({
                let state = state.clone();
                let update = update.clone();
                move |pe: PointerEvent| {
                    state.borrow_mut().dragging_sv = true;
                    update(&pe);
                }
            })
            .on_pointer_move({
                let state = state.clone();
                let update = update.clone();
                move |pe: PointerEvent| {
                    if state.borrow().dragging_sv {
                        update(&pe);
                    }
                }
            })
            .on_pointer_up({
                let state = state.clone();
                let on_commit = on_commit.clone();
                move |_pe: PointerEvent| {
                    if state.borrow_mut().dragging_sv {
                        state.borrow_mut().dragging_sv = false;
                        on_commit(state.borrow().color());
                    }
                }
            })
            .on_pointer_cancel({
                let state = state.clone();
                move |pe: PointerEvent| {
                    pe.consume();
                    state.borrow_mut().dragging_sv = false;
                }
            })
            .on_pointer_leave({
                let state = state.clone();
                let on_commit = on_commit.clone();
                move |_pe: PointerEvent| {
                    if state.borrow_mut().dragging_sv {
                        state.borrow_mut().dragging_sv = false;
                        on_commit(state.borrow().color());
                    }
                }
            }),
        move |scope| {
            let hue = state.borrow().hsv.h;
            paint_sv_square(scope, hue);
            let s = state.borrow();
            let w = scope.size.width.max(1.0);
            let h = scope.size.height.max(1.0);
            let px = (s.hsv.s as f32) * w;
            let py = (1.0 - s.hsv.v as f32) * h;
            let r = 5.0;
            scope.draw_rect_stroke(
                Rect {
                    x: px - r,
                    y: py - r,
                    w: r * 2.0,
                    h: r * 2.0,
                },
                Color::WHITE,
                Px(r),
                Px(2.0),
            );
            scope.draw_rect_stroke(
                Rect {
                    x: px - r - 1.0,
                    y: py - r - 1.0,
                    w: r * 2.0 + 2.0,
                    h: r * 2.0 + 2.0,
                },
                Color(0, 0, 0, 180),
                Px(r + 1.0),
                Px(1.0),
            );
        },
    )
}

/// Bake the saturation/value gradient as a small grid of solid rects (cheap,
// no shader needed). Sized to the actual scope so HiDPI stays covered.
fn paint_sv_square(scope: &mut DrawScope, hue: f64) {
    const CELLS: i32 = 24;
    let w = scope.size.width.max(1.0);
    let h = scope.size.height.max(1.0);
    let cell_w = w / CELLS as f32;
    let cell_h = h / CELLS as f32;
    for gy in 0..CELLS {
        for gx in 0..CELLS {
            let s = gx as f64 / (CELLS - 1) as f64;
            let v = 1.0 - gy as f64 / (CELLS - 1) as f64;
            let c = hsv_to_rgb(Hsv { h: hue, s, v }, 1.0);
            scope.draw_rect(
                Rect {
                    x: gx as f32 * cell_w,
                    y: gy as f32 * cell_h,
                    w: cell_w + 0.5,
                    h: cell_h + 0.5,
                },
                Color::from_rgba(
                    (c.r * 255.0) as u8,
                    (c.g * 255.0) as u8,
                    (c.b * 255.0) as u8,
                    255,
                ),
                Px(0.0),
            );
        }
    }
}

fn hue_strip(
    state: Rc<RefCell<PickerState>>,
    on_change: Rc<dyn Fn(ModelColor)>,
    on_commit: Rc<dyn Fn(ModelColor)>,
) -> View {
    use std::cell::Cell;
    let width_px = Rc::new(Cell::new(repose_core::dp_to_px(Dp(SV_SIZE)).0));
    let update = {
        let state = state.clone();
        let on_change = on_change.clone();
        let width_px = width_px.clone();
        move |pe: &PointerEvent| {
            let w = width_px.get().max(1.0);
            let h = (pe.position.x / w).clamp(0.0, 1.0) as f64 * 359.999;
            let mut s = state.borrow_mut();
            s.hsv.h = h;
            s.sync_hex();
            on_change(s.color());
        }
    };

    Canvas(
        Modifier::new()
            .width(Dp(SV_SIZE))
            .height(Dp(STRIP_H))
            .clip_rounded(Dp(6.0))
            .on_size_changed({
                let width_px = width_px.clone();
                move |size: Vec2| {
                    if size.x > 0.0 {
                        width_px.set(size.x);
                    }
                }
            })
            .on_pointer_down({
                let state = state.clone();
                let update = update.clone();
                move |pe: PointerEvent| {
                    state.borrow_mut().dragging_hue = true;
                    update(&pe);
                }
            })
            .on_pointer_move({
                let state = state.clone();
                let update = update.clone();
                move |pe: PointerEvent| {
                    if state.borrow().dragging_hue {
                        update(&pe);
                    }
                }
            })
            .on_pointer_up({
                let state = state.clone();
                let on_commit = on_commit.clone();
                move |_| {
                    if state.borrow_mut().dragging_hue {
                        state.borrow_mut().dragging_hue = false;
                        on_commit(state.borrow().color());
                    }
                }
            })
            .on_pointer_cancel({
                let state = state.clone();
                move |pe: PointerEvent| {
                    pe.consume();
                    state.borrow_mut().dragging_hue = false;
                }
            })
            .on_pointer_leave({
                let state = state.clone();
                let on_commit = on_commit.clone();
                move |_pe: PointerEvent| {
                    if state.borrow_mut().dragging_hue {
                        state.borrow_mut().dragging_hue = false;
                        on_commit(state.borrow().color());
                    }
                }
            }),
        move |scope| {
            const CELLS: i32 = 36;
            let w = scope.size.width.max(1.0);
            let h = scope.size.height.max(1.0);
            let cell_w = w / CELLS as f32;
            for i in 0..CELLS {
                let hue = i as f64 / (CELLS - 1) as f64 * 360.0;
                let c = hsv_to_rgb(
                    Hsv {
                        h: hue,
                        s: 1.0,
                        v: 1.0,
                    },
                    1.0,
                );
                scope.draw_rect(
                    Rect {
                        x: i as f32 * cell_w,
                        y: 0.0,
                        w: cell_w + 0.5,
                        h,
                    },
                    Color::from_rgba(
                        (c.r * 255.0) as u8,
                        (c.g * 255.0) as u8,
                        (c.b * 255.0) as u8,
                        255,
                    ),
                    Px(0.0),
                );
            }
            let hue = state.borrow().hsv.h;
            let x = (hue / 360.0) as f32 * w;
            draw_strip_cursor(scope, x, h);
        },
    )
}

fn alpha_strip(
    state: Rc<RefCell<PickerState>>,
    on_change: Rc<dyn Fn(ModelColor)>,
    on_commit: Rc<dyn Fn(ModelColor)>,
) -> View {
    use std::cell::Cell;
    let width_px = Rc::new(Cell::new(repose_core::dp_to_px(Dp(SV_SIZE)).0));
    let update = {
        let state = state.clone();
        let on_change = on_change.clone();
        let width_px = width_px.clone();
        move |pe: &PointerEvent| {
            let w = width_px.get().max(1.0);
            let a = (pe.position.x / w).clamp(0.0, 1.0) as f64;
            let mut s = state.borrow_mut();
            s.alpha = a;
            on_change(s.color());
        }
    };

    Canvas(
        Modifier::new()
            .width(Dp(SV_SIZE))
            .height(Dp(STRIP_H))
            .clip_rounded(Dp(6.0))
            .on_size_changed({
                let width_px = width_px.clone();
                move |size: Vec2| {
                    if size.x > 0.0 {
                        width_px.set(size.x);
                    }
                }
            })
            .on_pointer_down({
                let state = state.clone();
                let update = update.clone();
                move |pe: PointerEvent| {
                    state.borrow_mut().dragging_alpha = true;
                    update(&pe);
                }
            })
            .on_pointer_move({
                let state = state.clone();
                let update = update.clone();
                move |pe: PointerEvent| {
                    if state.borrow().dragging_alpha {
                        update(&pe);
                    }
                }
            })
            .on_pointer_up({
                let state = state.clone();
                let on_commit = on_commit.clone();
                move |_| {
                    if state.borrow_mut().dragging_alpha {
                        state.borrow_mut().dragging_alpha = false;
                        on_commit(state.borrow().color());
                    }
                }
            })
            .on_pointer_cancel({
                let state = state.clone();
                move |pe: PointerEvent| {
                    pe.consume();
                    state.borrow_mut().dragging_alpha = false;
                }
            })
            .on_pointer_leave({
                let state = state.clone();
                let on_commit = on_commit.clone();
                move |_pe: PointerEvent| {
                    if state.borrow_mut().dragging_alpha {
                        state.borrow_mut().dragging_alpha = false;
                        on_commit(state.borrow().color());
                    }
                }
            }),
        move |scope| {
            let th = theme();
            let w = scope.size.width.max(1.0);
            let h = scope.size.height.max(1.0);
            const CELL: f32 = 8.0;
            let cols = (w / CELL).ceil() as i32;
            for i in 0..cols {
                let bg = if i % 2 == 0 {
                    th.surface
                } else {
                    th.surface_container_high
                };
                scope.draw_rect(
                    Rect {
                        x: i as f32 * CELL,
                        y: 0.0,
                        w: CELL,
                        h,
                    },
                    bg,
                    Px(0.0),
                );
            }

            let base = state.borrow().color();
            const CELLS: i32 = 36;
            let cell_w = w / CELLS as f32;
            for i in 0..CELLS {
                let a = i as f64 / (CELLS - 1) as f64;
                let c = Color::from_rgba(
                    (base.r * 255.0) as u8,
                    (base.g * 255.0) as u8,
                    (base.b * 255.0) as u8,
                    (a * 255.0) as u8,
                );
                scope.draw_rect(
                    Rect {
                        x: i as f32 * cell_w,
                        y: 0.0,
                        w: cell_w + 0.5,
                        h,
                    },
                    c,
                    Px(0.0),
                );
            }
            let x = state.borrow().alpha as f32 * w;
            draw_strip_cursor(scope, x, h);
        },
    )
}

fn hex_row(
    state: Rc<RefCell<PickerState>>,
    on_change: Rc<dyn Fn(ModelColor)>,
    on_commit: Rc<dyn Fn(ModelColor)>,
) -> View {
    let draft = state.borrow().hex_draft.clone();
    let error = state.borrow().hex_error;

    Row(Modifier::new().gap(Dp(8.0)).align_items(AlignItems::CENTER)).child((
        TextField(
            Modifier::new()
                .width(Dp(120.0))
                .on_focus_changed(crate::shortcuts::note_text_focus),
            draft,
            {
                let state = state.clone();
                let on_change = on_change.clone();
                move |text: String| {
                    let mut s = state.borrow_mut();
                    s.hex_draft = text.clone();
                    match parse_hex(&text) {
                        Some(c) => {
                            s.hex_error = false;
                            let alpha = s.alpha;
                            s.hsv = rgb_to_hsv(c);
                            s.alpha = if text.trim_start_matches('#').len() == 8 {
                                c.a
                            } else {
                                alpha
                            };
                            on_change(s.color());
                        }
                        None => s.hex_error = true,
                    }
                }
            },
            TextFieldConfig {
                is_error: error,
                single_line: true,
                ..Default::default()
            },
        ),
        Box(Modifier::new()
            .width(Dp(28.0))
            .height(Dp(28.0))
            .clip_rounded(Dp(6.0))
            .background({
                let c = state.borrow().color();
                Color::from_rgba(
                    (c.r * 255.0) as u8,
                    (c.g * 255.0) as u8,
                    (c.b * 255.0) as u8,
                    (c.a * 255.0) as u8,
                )
            })
            .on_click({
                let state = state.clone();
                let on_commit = on_commit.clone();
                move || {
                    if !state.borrow().hex_error {
                        on_commit(state.borrow().color());
                    }
                }
            })),
    ))
}

fn swatch_row(
    state: Rc<RefCell<PickerState>>,
    swatches: Vec<ModelColor>,
    on_change: Rc<dyn Fn(ModelColor)>,
    on_commit: Rc<dyn Fn(ModelColor)>,
    on_add_swatch: Rc<dyn Fn(ModelColor)>,
) -> View {
    let th = theme();
    let mut cells: Vec<View> = swatches
        .into_iter()
        .map(|c| {
            swatch_cell(c, {
                let state = state.clone();
                let on_change = on_change.clone();
                let on_commit = on_commit.clone();
                move || {
                    state.borrow_mut().set_color(c);
                    on_change(c);
                    on_commit(c);
                }
            })
        })
        .collect();

    // "+" cell: save the current color as a new swatch.
    cells.push(
        Box(Modifier::new()
            .width(Dp(20.0))
            .height(Dp(20.0))
            .clip_rounded(Dp(4.0))
            .background(th.surface_container_low)
            .on_click({
                let state = state.clone();
                let on_add_swatch = on_add_swatch.clone();
                move || on_add_swatch(state.borrow().color())
            }))
        .child(
            Text("+")
                .size(th.typography.label_medium)
                .color(th.on_surface_variant),
        ),
    );

    Row(Modifier::new().gap(Dp(4.0))).child(cells)
}

fn swatch_cell(c: ModelColor, on_click: impl Fn() + 'static) -> View {
    Box(Modifier::new()
        .width(Dp(20.0))
        .height(Dp(20.0))
        .clip_rounded(Dp(4.0))
        .border(Dp(1.0), theme().outline_variant, Dp(4.0))
        .background(Color::from_rgba(
            (c.r * 255.0) as u8,
            (c.g * 255.0) as u8,
            (c.b * 255.0) as u8,
            (c.a * 255.0) as u8,
        ))
        .on_click(on_click))
}

fn draw_strip_cursor(scope: &mut DrawScope, x: f32, h: f32) {
    let w = 3.0;
    scope.draw_rect(
        Rect {
            x: x - 1.5,
            y: -2.0,
            w,
            h: h + 4.0,
        },
        Color::WHITE,
        Px(1.0),
    );
    scope.draw_rect_stroke(
        Rect {
            x: x - 1.5,
            y: -2.0,
            w,
            h: h + 4.0,
        },
        Color(0, 0, 0, 180),
        Px(1.0),
        Px(1.0),
    );
}
