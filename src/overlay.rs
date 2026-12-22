//! The alarm flash: a full-screen Wayland layer-shell overlay that alternates
//! red and white with a big "WAKE UP!" and exits on any click or key.
//! Runs as `wake-up-buddy overlay`, a separate process, so it never shares a
//! process with the tray or the window.

use std::num::NonZeroU32;
use std::time::Instant;

use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState, FrameCallbackData},
    delegate_registry,
    output::{OutputHandler, OutputState},
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        keyboard::{KeyEvent, KeyboardHandler, Keysym, Modifiers, RawModifiers},
        pointer::{PointerEvent, PointerEventKind, PointerHandler},
        Capability, SeatHandler, SeatState,
    },
    shell::{
        wlr_layer::{Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface, LayerSurfaceConfigure},
        WaylandSurface,
    },
    shm::{slot::SlotPool, Shm, ShmHandler},
};
use wayland_client::{
    globals::registry_queue_init,
    protocol::{wl_keyboard, wl_output, wl_pointer, wl_seat, wl_shm, wl_surface},
    Connection, QueueHandle,
};

use crate::config::AlarmSound;

const RED: u32 = 0xFFE0_1010;
const WHITE: u32 = 0xFFFF_FFFF;

/// How the flash looks for each alarm: two colours and how fast they swap.
pub struct Look {
    pub a: u32,
    pub b: u32,
    pub flash_ms: u128,
}

pub fn look(kind: AlarmSound) -> Look {
    match kind {
        AlarmSound::Nuclear => Look { a: RED, b: WHITE, flash_ms: 250 },
        AlarmSound::Mother => Look { a: 0xFFF0_8020, b: 0xFFFF_F0D0, flash_ms: 500 },
        AlarmSound::CatPaw => Look { a: 0xFFB8_A8E8, b: 0xFFFB_E4EC, flash_ms: 1000 },
    }
}

/// Paint one flash phase into an ARGB8888 canvas: background colour by
/// phase, the message in the other colour, centred (8×8 font, up to 40 chars).
pub fn render(width: u32, height: u32, phase: bool, canvas: &mut [u8], look: &Look, message: &str) {
    let (bg, fg) = if phase { (look.a, look.b) } else { (look.b, look.a) };
    for px in canvas.chunks_exact_mut(4) {
        px.copy_from_slice(&bg.to_le_bytes());
    }
    use font8x8::UnicodeFonts;
    let text: Vec<char> = message.chars().take(40).collect();
    let cols = (text.len().max(1) as u32) * 8;
    let scale = (width * 9 / 10 / cols).min(height / 3 / 8).max(1);
    let (tw, th) = (cols * scale, 8 * scale);
    let (x0, y0) = (width.saturating_sub(tw) / 2, height.saturating_sub(th) / 2);
    for (i, c) in text.iter().enumerate() {
        let g = font8x8::BASIC_FONTS.get(*c).unwrap_or([0; 8]);
        for (row, bits) in g.iter().enumerate() {
            for col in 0..8u32 {
                if bits & (1 << col) == 0 {
                    continue;
                }
                let gx = x0 + (i as u32 * 8 + col) * scale;
                let gy = y0 + row as u32 * scale;
                if gx >= width {
                    continue;
                }
                for y in gy..(gy + scale).min(height) {
                    let start = ((y * width + gx) * 4) as usize;
                    let end = ((y * width + (gx + scale).min(width)) * 4) as usize;
                    for px in canvas[start..end].chunks_exact_mut(4) {
                        px.copy_from_slice(&fg.to_le_bytes());
                    }
                }
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Done {
    No,
    /// A click or key press: he's dismissed it.
    Input,
    /// The compositor took the surface away (screen locked, output gone).
    Closed,
}

/// Only a click or key is a dismissal; the alarm keeps ringing otherwise.
pub fn exit_code(d: Done) -> i32 {
    match d {
        Done::Input => 0,
        Done::No | Done::Closed => 3,
    }
}

/// Show the overlay until a click or key press (exit 0). Exits 3 if the
/// compositor closes it, 2 if it can't show it (no Wayland, no layer shell).
pub fn run_overlay(kind: AlarmSound, message: String) -> ! {
    match try_run(kind, message) {
        Ok(d) => std::process::exit(exit_code(d)),
        Err(e) => {
            eprintln!("overlay: {e}");
            std::process::exit(2)
        }
    }
}

fn try_run(kind: AlarmSound, message: String) -> anyhow::Result<Done> {
    let conn = Connection::connect_to_env()?;
    let (globals, mut queue) = registry_queue_init(&conn)?;
    let qh = queue.handle();
    let compositor = CompositorState::bind(&globals, &qh)?;
    let layer_shell = LayerShell::bind(&globals, &qh)?;
    let shm = Shm::bind(&globals, &qh)?;
    let surface = compositor.create_surface(&qh);
    let layer = layer_shell.create_layer_surface(&qh, surface, Layer::Overlay, Some("wake-up-buddy"), None);
    layer.set_anchor(Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT);
    layer.set_exclusive_zone(-1);
    layer.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
    layer.set_size(0, 0);
    layer.commit();
    let pool = SlotPool::new(1920 * 1080 * 4, &shm)?;
    let mut o = Overlay {
        registry_state: RegistryState::new(&globals),
        seat_state: SeatState::new(&globals, &qh),
        output_state: OutputState::new(&globals, &qh),
        shm,
        pool,
        layer,
        width: 1920,
        height: 1080,
        configured: false,
        done: Done::No,
        start: Instant::now(),
        last_phase: None,
        look: look(kind),
        message,
        keyboard: None,
        pointer: None,
    };
    while o.done == Done::No {
        queue.blocking_dispatch(&mut o)?;
    }
    Ok(o.done)
}

struct Overlay {
    registry_state: RegistryState,
    seat_state: SeatState,
    output_state: OutputState,
    shm: Shm,
    pool: SlotPool,
    layer: LayerSurface,
    width: u32,
    height: u32,
    configured: bool,
    done: Done,
    start: Instant,
    last_phase: Option<bool>,
    look: Look,
    message: String,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    pointer: Option<wl_pointer::WlPointer>,
}

impl Overlay {
    fn draw(&mut self, qh: &QueueHandle<Self>) {
        let phase = (self.start.elapsed().as_millis() / self.look.flash_ms).is_multiple_of(2);
        let surface = self.layer.wl_surface().clone();
        if self.last_phase != Some(phase) {
            let (w, h) = (self.width, self.height);
            if let Ok((buffer, canvas)) = self.pool.create_buffer(w as i32, h as i32, w as i32 * 4, wl_shm::Format::Argb8888) {
                render(w, h, phase, canvas, &self.look, &self.message);
                surface.damage_buffer(0, 0, w as i32, h as i32);
                let _ = buffer.attach_to(&surface);
                self.last_phase = Some(phase);
            }
        }
        surface.frame(qh, FrameCallbackData(surface.clone()));
        self.layer.commit();
    }
}

impl CompositorHandler for Overlay {
    fn scale_factor_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: i32) {}
    fn transform_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: wl_output::Transform) {}
    fn frame(&mut self, _: &Connection, qh: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: u32) {
        self.draw(qh);
    }
    fn surface_enter(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}
    fn surface_leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}
}

impl OutputHandler for Overlay {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output_state
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

impl LayerShellHandler for Overlay {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &LayerSurface) {
        self.done = Done::Closed;
    }
    fn configure(&mut self, _: &Connection, qh: &QueueHandle<Self>, _: &LayerSurface, c: LayerSurfaceConfigure, _: u32) {
        self.width = NonZeroU32::new(c.new_size.0).map_or(1920, NonZeroU32::get);
        self.height = NonZeroU32::new(c.new_size.1).map_or(1080, NonZeroU32::get);
        self.last_phase = None;
        if !self.configured {
            self.configured = true;
            self.draw(qh);
        }
    }
}

impl SeatHandler for Overlay {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat_state
    }
    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
    fn new_capability(&mut self, _: &Connection, qh: &QueueHandle<Self>, seat: wl_seat::WlSeat, cap: Capability) {
        if cap == Capability::Keyboard && self.keyboard.is_none() {
            self.keyboard = self.seat_state.get_keyboard(qh, &seat, None).ok();
        }
        if cap == Capability::Pointer && self.pointer.is_none() {
            self.pointer = self.seat_state.get_pointer(qh, &seat).ok();
        }
    }
    fn remove_capability(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat, cap: Capability) {
        if cap == Capability::Keyboard
            && let Some(k) = self.keyboard.take() {
                k.release();
            }
        if cap == Capability::Pointer
            && let Some(p) = self.pointer.take() {
                p.release();
            }
    }
    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
}

impl KeyboardHandler for Overlay {
    fn enter(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: &wl_surface::WlSurface, _: u32, _: &[u32], _: &[Keysym]) {}
    fn leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: &wl_surface::WlSurface, _: u32) {}
    fn press_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, _: KeyEvent) {
        self.done = Done::Input;
    }
    fn repeat_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, _: KeyEvent) {}
    fn release_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, _: KeyEvent) {}
    fn update_modifiers(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, _: Modifiers, _: RawModifiers, _: u32) {}
}

impl PointerHandler for Overlay {
    fn pointer_frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_pointer::WlPointer, events: &[PointerEvent]) {
        if events.iter().any(|e| matches!(e.kind, PointerEventKind::Press { .. })) {
            self.done = Done::Input;
        }
    }
}

impl ShmHandler for Overlay {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

delegate_registry!(Overlay);

impl ProvidesRegistryState for Overlay {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry_state
    }
    registry_handlers![OutputState, SeatState];
}

smithay_client_toolkit::delegate_dispatch2!(Overlay);

#[cfg(test)]
mod tests {
    use super::*;

    fn px(c: &[u8], w: u32, x: u32, y: u32) -> u32 {
        let i = ((y * w + x) * 4) as usize;
        u32::from_le_bytes([c[i], c[i + 1], c[i + 2], c[i + 3]])
    }

    #[test]
    fn render_phases_swap_colours_and_draw_text() {
        let (w, h) = (400u32, 300u32);
        let mut c = vec![0u8; (w * h * 4) as usize];
        let l = look(AlarmSound::Nuclear);
        render(w, h, true, &mut c, &l, "WAKE UP!");
        assert_eq!(px(&c, w, 0, 0), RED);
        let centre_row: Vec<u32> = (0..w).map(|x| px(&c, w, x, h / 2)).collect();
        assert!(centre_row.contains(&WHITE), "text drawn across the middle");
        render(w, h, false, &mut c, &l, "WAKE UP!");
        assert_eq!(px(&c, w, 0, 0), WHITE);
    }

    #[test]
    fn cat_paw_flash_is_soft_and_slow_and_shows_any_message() {
        let l = look(AlarmSound::CatPaw);
        assert!(l.flash_ms > look(AlarmSound::Nuclear).flash_ms);
        assert!(l.a != RED && l.b != RED);
        let (w, h) = (400u32, 300u32);
        let mut c = vec![0u8; (w * h * 4) as usize];
        render(w, h, true, &mut c, &l, "Time for a stretch, mate");
        let drawn = (0..w).filter(|&x| px(&c, w, x, h / 2) == l.b).count();
        assert!(drawn > 10, "lowercase message drawn");
    }

    #[test]
    fn compositor_close_is_not_a_dismissal() {
        assert_eq!(exit_code(Done::Input), 0);
        assert_ne!(exit_code(Done::Closed), 0);
    }
}
