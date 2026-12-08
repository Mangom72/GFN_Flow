//! XInput controllers as popup navigation, as the Python app's windows_controller.py:
//! D-pad or left stick moves, A selects, B goes back, LB/RB switch controls. Input counts only
//! while the popup has focus, and only after the controller has returned to neutral there,
//! so a button held while the popup opens does nothing.

use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Nav {
    Up,
    Down,
    Left,
    Right,
    /// Shift+Tab.
    Previous,
    /// Tab.
    Next,
    /// Enter.
    Activate,
    /// Escape.
    Back,
}

const BUTTONS: [(u16, Nav); 8] = [
    (0x1, Nav::Up),
    (0x2, Nav::Down),
    (0x4, Nav::Left),
    (0x8, Nav::Right),
    (0x100, Nav::Previous),
    (0x200, Nav::Next),
    (0x1000, Nav::Activate),
    (0x2000, Nav::Back),
];
const STICK: i16 = 17000;

#[repr(C)]
#[derive(Default)]
struct State {
    packet: u32,
    buttons: u16,
    left_trigger: u8,
    right_trigger: u8,
    left_x: i16,
    left_y: i16,
    right_x: i16,
    right_y: i16,
}

type GetState = unsafe extern "system" fn(u32, *mut State) -> u32;

/// The button mask with the left stick folded into the D-pad.
fn mask(state: &State) -> u16 {
    let mut buttons = state.buttons;
    buttons |= if state.left_x < -STICK { 4 } else if state.left_x > STICK { 8 } else { 0 };
    buttons |= if state.left_y < -STICK { 2 } else if state.left_y > STICK { 1 } else { 0 };
    buttons
}

#[derive(Default)]
struct Pad {
    previous: Option<u16>,
    neutral: bool,
}

impl Pad {
    /// Newly pressed navigation for this controller's `buttons`.
    fn update(&mut self, buttons: u16, focused: bool) -> Vec<Nav> {
        let before = self.previous.unwrap_or(buttons);
        self.previous = Some(buttons);
        if !focused {
            self.neutral = false;
        } else if buttons == 0 {
            self.neutral = true;
        } else if self.neutral {
            return BUTTONS.iter().filter(|(bit, _)| buttons & !before & bit != 0).map(|(_, nav)| *nav).collect();
        }
        Vec::new()
    }
}

pub struct Gamepads {
    read: Option<GetState>,
    pads: [Pad; 4],
}

impl Gamepads {
    /// Controllers through xinput1_4.dll; without it, polling finds nothing.
    pub fn new() -> Self {
        let read = unsafe {
            let library = LoadLibraryW(crate::wide("xinput1_4.dll").as_ptr());
            if library.is_null() {
                None
            } else {
                GetProcAddress(library, c"XInputGetState".as_ptr().cast())
                    .map(|f| std::mem::transmute::<unsafe extern "system" fn() -> isize, GetState>(f))
            }
        };
        Gamepads { read, pads: Default::default() }
    }

    pub fn available(&self) -> bool {
        self.read.is_some()
    }

    pub fn poll(&mut self, focused: bool) -> Vec<Nav> {
        let Some(read) = self.read else { return Vec::new() };
        let mut actions = Vec::new();
        for (index, pad) in self.pads.iter_mut().enumerate() {
            let mut state = State::default();
            if unsafe { read(index as u32, &mut state) } != 0 {
                *pad = Pad::default(); // Disconnected.
                continue;
            }
            actions.extend(pad.update(mask(&state), focused));
        }
        actions
    }
}

impl Default for Gamepads {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presses_count_only_after_neutral_while_focused() {
        let mut pad = Pad::default();
        assert!(pad.update(0x1000, true).is_empty(), "held when the popup opened");
        assert!(pad.update(0, true).is_empty());
        assert_eq!(pad.update(0x1000, true), [Nav::Activate]);
        assert!(pad.update(0x1000, true).is_empty(), "still held");
        assert_eq!(pad.update(0x1000 | 0x200, true), [Nav::Next]);
        assert!(pad.update(0, false).is_empty());
        assert!(pad.update(0x2000, true).is_empty(), "focus came back with a button down");
    }

    #[test]
    fn the_left_stick_acts_as_the_d_pad() {
        let state = State { left_x: -20000, left_y: 20000, ..State::default() };
        assert_eq!(mask(&state), 4 | 1);
        assert_eq!(mask(&State { left_x: 100, ..State::default() }), 0);
    }

    #[test]
    fn polling_without_controllers_is_harmless() {
        let mut pads = Gamepads::new();
        let _ = pads.poll(false);
    }
}
