//! Game controllers: listened to in the background, and only while this window is the one in use.
use eframe::egui;
use gilrs::{Axis, Button, EventType, GamepadId, Gilrs};
use std::sync::atomic::{AtomicU8, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Clone, Default, Debug)]
pub struct Now {
    /// To the right and up.
    pub left: [f32; 2],
    pub right: [f32; 2],
    /// Left and right, 0 to 1.
    pub triggers: [f32; 2],
    /// One of the shoulder buttons is held.
    pub fast: bool,
    /// Since the last picture.
    pub pressed: Vec<Button>,
    pub sony: bool,
}
impl Now {
    pub fn hit(&self, b: Button) -> bool {
        self.pressed.contains(&b)
    }
    fn idle(&self) -> bool {
        self.pressed.is_empty() && !self.fast && [self.left, self.right, self.triggers].iter().flatten().all(|v| *v == 0.0)
    }
    /// As printed on the button.
    pub fn name(&self, b: Button) -> &'static str {
        match (b, self.sony) {
            (Button::South, true) => "Cross",
            (Button::East, true) => "Circle",
            (Button::West, true) => "Square",
            (Button::North, true) => "Triangle",
            (Button::South, _) => "A",
            (Button::East, _) => "B",
            (Button::West, _) => "X",
            (Button::North, _) => "Y",
            (Button::Start, true) => "Options",
            (Button::Start, _) => "Menu",
            (Button::Select, true) => "Create",
            (Button::Select, _) => "View",
            (Button::RightThumb, true) => "R3",
            (Button::RightThumb, _) => "RS",
            (Button::LeftThumb, true) => "L3",
            (Button::LeftThumb, _) => "LS",
            _ => "",
        }
    }
    pub fn both(&self) -> &'static str {
        if self.sony { "L2 R2" } else { "LT RT" }
    }
    pub fn shoulder(&self) -> &'static str {
        if self.sony { "L1" } else { "LB" }
    }
}

const ASLEEP: u8 = 0;
/// Only buttons matter.
const BUTTONS: u8 = 1;
const ALL: u8 = 2;

#[derive(Default)]
struct Shared {
    now: Mutex<Now>,
    awake: AtomicU8,
}
impl Shared {
    fn put(&self, ctx: &egui::Context, mut now: Now, pressed: Vec<Button>) {
        let awake = self.awake.load(Relaxed);
        let wake = awake == ALL || awake == BUTTONS && !pressed.is_empty();
        {
            let mut n = self.now.lock().unwrap_or_else(|e| e.into_inner());
            if awake != ASLEEP {
                now.pressed = std::mem::take(&mut n.pressed);
                now.pressed.extend(pressed);
            }
            *n = now;
        }
        if wake {
            ctx.request_repaint();
        }
    }
}
#[derive(Default)]
pub struct Pad {
    shared: Arc<Shared>,
    started: bool,
    pub now: Now,
    /// Used after the mouse and the keyboard.
    pub on: bool,
}
impl Pad {
    pub fn start(&mut self, ctx: &egui::Context) {
        if !std::mem::replace(&mut self.started, true) {
            let (shared, ctx) = (Arc::downgrade(&self.shared), ctx.clone());
            // Without one there is just no controller.
            let _ = crate::sys::thread::Builder::new().name("controller".into()).spawn(move || listen(shared, ctx));
        }
    }
    /// What the page read from a controller, because only a page can: sticks (up is negative there),
    /// triggers, and the buttons in the order of the "standard gamepad" of browsers, as bits.
    #[cfg(target_arch = "wasm32")]
    pub fn from_page(&self, ctx: &egui::Context, axes: [f32; 6], held: u32, pressed: u32, sony: bool) {
        use Button::*;
        const ORDER: [Button; 16] = [South, East, West, North, LeftTrigger, RightTrigger, LeftTrigger2, RightTrigger2, Select, Start, LeftThumb, RightThumb, DPadUp, DPadDown, DPadLeft, DPadRight];
        let now = Now {
            left: stick(axes[0], -axes[1]),
            right: stick(axes[2], -axes[3]),
            triggers: [axes[4], axes[5]].map(trigger),
            fast: held >> 4 & 3 != 0,
            sony,
            pressed: vec![],
        };
        let pressed = ORDER.iter().enumerate().filter(|(i, _)| pressed >> i & 1 == 1).map(|x| *x.1).collect();
        self.shared.put(ctx, now, pressed);
    }
    /// Once for every picture.
    pub fn read(&mut self, ctx: &egui::Context, all: bool) {
        let (focused, other) = ctx.input(|i| {
            let used = |e: &egui::Event| matches!(e, egui::Event::PointerMoved(_) | egui::Event::PointerButton { .. } | egui::Event::Key { .. } | egui::Event::MouseWheel { .. });
            (i.focused, i.events.iter().any(used))
        });
        self.shared.awake.store(if !focused { ASLEEP } else if all { ALL } else { BUTTONS }, Relaxed);
        let mut n = self.shared.now.lock().unwrap_or_else(|e| e.into_inner());
        let pressed = std::mem::take(&mut n.pressed);
        self.now = if focused { Now { pressed, ..n.clone() } } else { Now::default() };
        self.on = focused && (!self.now.idle() || self.on && !other);
    }
    #[cfg(test)]
    pub fn feed(&self, now: Now) {
        *self.shared.now.lock().unwrap() = now;
    }
}

/// Nothing near the middle, where sticks never rest exactly, and gentle after that.
fn stick(x: f32, y: f32) -> [f32; 2] {
    let l = x.hypot(y);
    if l.is_nan() || l < 0.15 {
        return [0.0; 2];
    }
    let k = ((l - 0.15) / 0.8).min(1.0).powf(1.6) / l;
    [x * k, y * k]
}

/// They do not always rest at nothing.
fn trigger(v: f32) -> f32 {
    if v > 0.06 { v.min(1.0) } else { 0.0 }
}

fn listen(shared: std::sync::Weak<Shared>, ctx: egui::Context) {
    let Ok(mut g) = Gilrs::new() else { return };
    // The one used last. Some keyboards and mice call themselves controllers, and never move.
    let mut id: Option<GamepadId> = None;
    loop {
        let mut next = g.next_event_blocking(Some(Duration::from_secs(1)));
        let Some(shared) = shared.upgrade() else { return };
        if next.is_none() {
            continue;
        }
        let mut pressed = vec![];
        while let Some(e) = next {
            match e.event {
                EventType::ButtonPressed(b, _) => {
                    id = Some(e.id);
                    pressed.push(b);
                }
                EventType::AxisChanged(_, v, _) if v.abs() > 0.5 => id = Some(e.id),
                EventType::Disconnected if id == Some(e.id) => id = None,
                _ => {}
            }
            next = g.next_event();
        }
        let mut now = Now::default();
        if let Some(p) = id.and_then(|i| g.connected_gamepad(i)) {
            let axis = |a| p.value(a);
            let pull = |b| p.button_data(b).map_or(0.0, |d| d.value()).clamp(0.0, 1.0);
            now.left = stick(axis(Axis::LeftStickX), axis(Axis::LeftStickY));
            now.right = stick(axis(Axis::RightStickX), axis(Axis::RightStickY));
            now.triggers = [Button::LeftTrigger2, Button::RightTrigger2].map(|b| trigger(pull(b)));
            now.fast = p.is_pressed(Button::LeftTrigger) || p.is_pressed(Button::RightTrigger);
            now.sony = p.vendor_id() == Some(0x054c);
        }
        shared.put(&ctx, now, pressed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sticks_rest_and_reach_the_end() {
        assert_eq!(stick(0.1, -0.1), [0.0; 2]);
        assert_eq!(stick(1.0, 0.0), [1.0, 0.0]);
        let [x, y] = stick(-0.5, 0.5);
        assert!(x < 0.0 && y > 0.0 && x.hypot(y) < 0.71);
    }
    #[test]
    fn only_in_the_window_in_use() {
        let (ctx, mut p) = (egui::Context::default(), Pad::default());
        let see = |p: &mut Pad, focused, events| {
            ctx.run_ui(egui::RawInput { focused, events, ..Default::default() }, |_| {}).textures_delta.clear();
            p.read(&ctx, true);
        };
        let push = || Now { left: [1.0, 0.0], pressed: vec![Button::South], ..Default::default() };
        p.feed(push());
        see(&mut p, false, vec![]);
        assert!(p.now.idle() && !p.on);
        // What was pressed elsewhere is forgotten.
        see(&mut p, true, vec![]);
        assert!(!p.now.hit(Button::South) && p.now.left == [1.0, 0.0] && p.on);
        p.feed(push());
        see(&mut p, true, vec![]);
        assert!(p.now.hit(Button::South));
        see(&mut p, true, vec![]);
        assert!(!p.now.hit(Button::South));
        // The mouse takes over once the controller rests.
        p.feed(Now::default());
        see(&mut p, true, vec![]);
        assert!(p.on);
        see(&mut p, true, vec![egui::Event::PointerMoved(egui::pos2(5.0, 5.0))]);
        assert!(!p.on);
    }
    /// Which controllers are found on this computer.
    #[test]
    #[ignore]
    fn controllers_here() {
        let g = Gilrs::new().expect("controllers can be read");
        for (_, p) in g.gamepads() {
            println!("{} vendor {:04x?} mapping {:?} {:?}", p.name(), p.vendor_id(), p.mapping_source(), [Button::South, Button::North, Button::West, Button::LeftTrigger2, Button::DPadUp].map(|b| p.button_code(b).is_some()));
            println!("sticks {:?}", [Axis::LeftStickX, Axis::LeftStickY, Axis::RightStickX, Axis::RightStickY].map(|a| p.axis_code(a).map(|_| p.value(a))));
        }
    }
}
