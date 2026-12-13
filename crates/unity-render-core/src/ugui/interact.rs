//! CPU pointer hit-testing and interactive state for Unity uGUI `Button`, `Toggle` and `Slider`.

use std::collections::HashMap;

use super::{ResolvedNode, UguiLayout, UguiScene, UguiSelectable, UguiSelectableKind};

/// High-level UI event emitted by [`UguiInteractionState`].
#[derive(Debug, Clone, PartialEq)]
pub enum UguiEvent {
    Clicked {
        node_index: usize,
        node_id: u64,
        name: String,
    },
    Toggled {
        node_index: usize,
        node_id: u64,
        name: String,
        is_on: bool,
    },
    SliderChanged {
        node_index: usize,
        node_id: u64,
        name: String,
        value: f32,
    },
}

/// Mutable runtime interaction state kept alongside an immutable [`UguiScene`].
#[derive(Debug, Clone, Default)]
pub struct UguiInteractionState {
    hovered: Option<usize>,
    pressed: Option<usize>,
    selected: Option<usize>,
    dragging_slider: Option<usize>,
    toggle_overrides: HashMap<usize, bool>,
    slider_overrides: HashMap<usize, f32>,
}

impl UguiInteractionState {
    /// Create a fresh idle interaction state.
    pub fn new() -> Self {
        Self::default()
    }

    /// Currently hovered selectable node index, if any.
    pub fn hovered_node(&self) -> Option<usize> {
        self.hovered
    }

    /// Currently pressed selectable node index, if any.
    pub fn pressed_node(&self) -> Option<usize> {
        self.pressed
    }

    /// Currently selected selectable node index, if any.
    pub fn selected_node(&self) -> Option<usize> {
        self.selected
    }

    /// Whether a uGUI control is currently held down or actively dragging a slider.
    pub fn is_pointer_active(&self) -> bool {
        self.pressed.is_some() || self.dragging_slider.is_some()
    }

    /// Clear the current uGUI hover state (used when a higher-priority custom UI overlay sits
    /// under the pointer so uGUI controls underneath do not appear hovered).
    pub fn clear_hover(&mut self) {
        self.hovered = None;
    }

    /// Cancel any in-flight uGUI hover, press or slider drag (used when a higher-priority custom
    /// UI consumes a pointer event or when the window loses focus).
    pub fn cancel_pointer(&mut self) {
        self.hovered = None;
        self.pressed = None;
        self.dragging_slider = None;
    }

    /// Process a pointer movement to screen pixel `(x, y)`.
    ///
    /// Returns `(consumed, events)` where `consumed` is `true` if a raycast-blocking UI element or
    /// an active slider drag captured the pointer.
    pub fn pointer_move(
        &mut self,
        scene: &UguiScene,
        layout: &UguiLayout,
        x: f32,
        y: f32,
    ) -> (bool, Vec<UguiEvent>) {
        if let Some(slider_idx) = self.dragging_slider {
            let mut events = Vec::new();
            if let Some(ev) = self.update_slider_from_x(scene, layout, slider_idx, x) {
                events.push(ev);
            }
            return (true, events);
        }

        let (consumed, hit_sel) = hit_test(scene, layout, x, y);
        self.hovered = hit_sel;
        (consumed, Vec::new())
    }

    /// Process a primary pointer button press at screen pixel `(x, y)`.
    pub fn pointer_down(
        &mut self,
        scene: &UguiScene,
        layout: &UguiLayout,
        x: f32,
        y: f32,
    ) -> (bool, Vec<UguiEvent>) {
        let (consumed, hit_sel) = hit_test(scene, layout, x, y);
        self.hovered = hit_sel;
        let mut events = Vec::new();

        if let Some(sel_idx) = hit_sel {
            self.pressed = Some(sel_idx);
            self.selected = Some(sel_idx);
            if let Some(sel) = scene.nodes.get(sel_idx).and_then(|n| n.selectable.as_ref()) {
                if sel.kind == UguiSelectableKind::Slider {
                    self.dragging_slider = Some(sel_idx);
                    if let Some(ev) = self.update_slider_from_x(scene, layout, sel_idx, x) {
                        events.push(ev);
                    }
                }
            }
        } else {
            self.pressed = None;
            self.dragging_slider = None;
        }

        (consumed, events)
    }

    /// Process a primary pointer button release at screen pixel `(x, y)`.
    pub fn pointer_up(
        &mut self,
        scene: &UguiScene,
        layout: &UguiLayout,
        x: f32,
        y: f32,
    ) -> (bool, Vec<UguiEvent>) {
        let was_pressed = self.pressed.take();
        let was_dragging = self.dragging_slider.take();
        let (consumed, hit_sel) = hit_test(scene, layout, x, y);
        self.hovered = hit_sel;

        if was_dragging.is_some() {
            return (true, Vec::new());
        }

        let mut events = Vec::new();
        if let Some(pressed_idx) = was_pressed {
            if hit_sel == Some(pressed_idx) {
                if let Some(node) = scene.nodes.get(pressed_idx) {
                    if let Some(sel) = &node.selectable {
                        match sel.kind {
                            UguiSelectableKind::Button | UguiSelectableKind::Selectable => {
                                events.push(UguiEvent::Clicked {
                                    node_index: pressed_idx,
                                    node_id: node.id,
                                    name: node.name.clone(),
                                });
                            }
                            UguiSelectableKind::Toggle => {
                                let prev = self
                                    .toggle_overrides
                                    .get(&pressed_idx)
                                    .copied()
                                    .unwrap_or(sel.is_on);
                                let next = !prev;
                                self.toggle_overrides.insert(pressed_idx, next);
                                events.push(UguiEvent::Toggled {
                                    node_index: pressed_idx,
                                    node_id: node.id,
                                    name: node.name.clone(),
                                    is_on: next,
                                });
                            }
                            UguiSelectableKind::Slider => {}
                        }
                    }
                }
                return (true, events);
            }
        }

        (consumed, events)
    }

    /// Return the RGBA colour tint applied to `node_index` by its owning [`UguiSelectable`]
    /// (either on the node itself or a selectable whose `target_graphic_node` points to it).
    pub fn color_tint_for(
        &self,
        scene: &UguiScene,
        node_index: usize,
        interactable: bool,
    ) -> [f32; 4] {
        let Some((owner_idx, sel)) = find_controlling_selectable(scene, node_index) else {
            return [1.0, 1.0, 1.0, 1.0];
        };

        let base = if !interactable || !sel.interactable {
            sel.disabled_color
        } else if self.pressed == Some(owner_idx) {
            sel.pressed_color
        } else if self.hovered == Some(owner_idx) {
            sel.highlighted_color
        } else if self.selected == Some(owner_idx) {
            sel.selected_color
        } else {
            sel.normal_color
        };

        let m = sel.color_multiplier.max(0.0);
        [
            (base[0] * m).clamp(0.0, 1.0),
            (base[1] * m).clamp(0.0, 1.0),
            (base[2] * m).clamp(0.0, 1.0),
            (base[3] * m).clamp(0.0, 1.0),
        ]
    }

    /// Effective runtime `is_on` value for a `Toggle` node (runtime override or initial scene value).
    pub fn toggle_value(&self, scene: &UguiScene, node_index: usize) -> Option<bool> {
        let sel = scene.nodes.get(node_index)?.selectable.as_ref()?;
        if sel.kind != UguiSelectableKind::Toggle {
            return None;
        }
        Some(
            self.toggle_overrides
                .get(&node_index)
                .copied()
                .unwrap_or(sel.is_on),
        )
    }

    /// Effective runtime value for a `Slider` node (runtime override or initial scene value).
    pub fn slider_value(&self, scene: &UguiScene, node_index: usize) -> Option<f32> {
        let sel = scene.nodes.get(node_index)?.selectable.as_ref()?;
        if sel.kind != UguiSelectableKind::Slider {
            return None;
        }
        Some(
            self.slider_overrides
                .get(&node_index)
                .copied()
                .unwrap_or(sel.slider_value),
        )
    }

    fn update_slider_from_x(
        &mut self,
        scene: &UguiScene,
        layout: &UguiLayout,
        slider_idx: usize,
        x: f32,
    ) -> Option<UguiEvent> {
        let node = scene.nodes.get(slider_idx)?;
        let sel = node.selectable.as_ref()?;
        if sel.kind != UguiSelectableKind::Slider {
            return None;
        }
        let resolved = layout.find_node(slider_idx)?;
        let span = (resolved.screen_max[0] - resolved.screen_min[0]).max(1e-4);
        let t = ((x - resolved.screen_min[0]) / span).clamp(0.0, 1.0);
        let new_val = sel.slider_min + (sel.slider_max - sel.slider_min) * t;
        let prev = self
            .slider_overrides
            .get(&slider_idx)
            .copied()
            .unwrap_or(sel.slider_value);
        self.slider_overrides.insert(slider_idx, new_val);
        if (new_val - prev).abs() > 1e-6 {
            Some(UguiEvent::SliderChanged {
                node_index: slider_idx,
                node_id: node.id,
                name: node.name.clone(),
                value: new_val,
            })
        } else {
            None
        }
    }
}

fn find_controlling_selectable(
    scene: &UguiScene,
    node_index: usize,
) -> Option<(usize, &UguiSelectable)> {
    if let Some(sel) = scene
        .nodes
        .get(node_index)
        .and_then(|n| n.selectable.as_ref())
    {
        if sel.target_graphic_node.is_none() || sel.target_graphic_node == Some(node_index) {
            return Some((node_index, sel));
        }
    }
    for (idx, node) in scene.nodes.iter().enumerate() {
        if let Some(sel) = &node.selectable {
            if sel.target_graphic_node == Some(node_index) {
                return Some((idx, sel));
            }
        }
    }
    None
}

/// Front-to-back raycast against `layout.nodes`.
///
/// Returns `(consumed, interactable_selectable_node_index)`.
fn hit_test(scene: &UguiScene, layout: &UguiLayout, x: f32, y: f32) -> (bool, Option<usize>) {
    for resolved in layout.nodes.iter().rev() {
        if !resolved.blocks_raycasts || resolved.alpha <= 0.0 {
            continue;
        }
        if let Some(clip) = resolved.clip_rect {
            if x < clip[0] || x > clip[2] || y < clip[1] || y > clip[3] {
                continue;
            }
        }
        if !point_in_resolved(resolved, x, y) {
            continue;
        }

        let Some(node) = scene.nodes.get(resolved.node_index) else {
            continue;
        };
        let graphic_hit = node.graphic.as_ref().is_some_and(|g| g.raycast_target());
        let has_selectable = node.selectable.is_some();
        if !graphic_hit && !has_selectable {
            continue;
        }

        // Walk up the parent chain from this hit node to find the nearest interactable Selectable
        // (matching Unity EventSystem pointer bubbling).
        let mut cursor = Some(resolved.node_index);
        let mut guard = 0usize;
        while let Some(cur_idx) = cursor {
            guard += 1;
            if guard > 256 {
                break;
            }
            if let Some(cur_node) = scene.nodes.get(cur_idx) {
                if let Some(sel) = &cur_node.selectable {
                    let group_interactable = layout
                        .find_node(cur_idx)
                        .map(|r| r.interactable)
                        .unwrap_or(resolved.interactable);
                    if group_interactable && sel.interactable {
                        return (true, Some(cur_idx));
                    }
                    // Hit a non-interactable selectable: still consumes the raycast, no event.
                    return (true, None);
                }
            }
            cursor = layout.find_node(cur_idx).and_then(|r| r.parent_node);
        }

        return (true, None);
    }
    (false, None)
}

fn point_in_resolved(resolved: &ResolvedNode, x: f32, y: f32) -> bool {
    let (px, py) = if resolved.rotation_z.abs() >= 1e-5 {
        // Inverse of screen-space rotation (-rotation_z) is +rotation_z.
        let (s, c) = resolved.rotation_z.sin_cos();
        let dx = x - resolved.pivot_screen[0];
        let dy = y - resolved.pivot_screen[1];
        (
            resolved.pivot_screen[0] + dx * c - dy * s,
            resolved.pivot_screen[1] + dx * s + dy * c,
        )
    } else {
        (x, y)
    };
    px >= resolved.screen_min[0]
        && px <= resolved.screen_max[0]
        && py >= resolved.screen_min[1]
        && py <= resolved.screen_max[1]
}
