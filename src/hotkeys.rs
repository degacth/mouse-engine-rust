use std::collections::{BTreeSet, HashMap};
use std::error::Error;

use x11rb::connection::Connection;
use x11rb::protocol::xproto::{self, GrabMode, Keycode, Window};
use x11rb::rust_connection::RustConnection;

use crate::config::HotkeyConfig;

// Keysym values from the X11 keysymdef.h. x11rb 0.14 does not ship the table.
const KEYSYM_H: u32 = 0x0068;
const KEYSYM_J: u32 = 0x006a;
const KEYSYM_K: u32 = 0x006b;
const KEYSYM_L: u32 = 0x006c;
const KEYSYM_CAPS_LOCK: u32 = 0xffe5;
const KEYSYM_NUM_LOCK: u32 = 0xff7f;
const KEYSYM_SHIFT_L: u32 = 0xffe1;
const KEYSYM_SHIFT_R: u32 = 0xffe2;
const KEYSYM_CONTROL_L: u32 = 0xffe3;
const KEYSYM_CONTROL_R: u32 = 0xffe4;
const KEYSYM_ALT_L: u32 = 0xffe9;
const KEYSYM_ALT_R: u32 = 0xffea;
const KEYSYM_SUPER_L: u32 = 0xffeb;
const KEYSYM_SUPER_R: u32 = 0xffec;
const KEYSYM_U: u32 = 0x0075;

/// Keycodes of every key the driver looks at. Missing right-hand keys are
/// stored as 0, which is never a valid keycode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyCodes {
    pub h: Keycode,
    pub j: Keycode,
    pub k: Keycode,
    pub l: Keycode,
    pub u: Keycode,
    pub ctrl_l: Keycode,
    pub ctrl_r: Keycode,
    pub shift_l: Keycode,
    pub shift_r: Keycode,
    pub alt_l: Keycode,
    pub alt_r: Keycode,
    pub super_l: Keycode,
    pub super_r: Keycode,
}

impl KeyCodes {
    fn resolve(map: &HashMap<u32, Keycode>) -> Result<Self, String> {
        Ok(Self {
            h: required(map, KEYSYM_H, "H")?,
            j: required(map, KEYSYM_J, "J")?,
            k: required(map, KEYSYM_K, "K")?,
            l: required(map, KEYSYM_L, "L")?,
            u: required(map, KEYSYM_U, "U")?,
            ctrl_l: required(map, KEYSYM_CONTROL_L, "left Ctrl")?,
            ctrl_r: map.get(&KEYSYM_CONTROL_R).copied().unwrap_or(0),
            shift_l: map.get(&KEYSYM_SHIFT_L).copied().unwrap_or(0),
            shift_r: map.get(&KEYSYM_SHIFT_R).copied().unwrap_or(0),
            alt_l: map.get(&KEYSYM_ALT_L).copied().unwrap_or(0),
            alt_r: map.get(&KEYSYM_ALT_R).copied().unwrap_or(0),
            super_l: required(map, KEYSYM_SUPER_L, "left Super")?,
            super_r: map.get(&KEYSYM_SUPER_R).copied().unwrap_or(0),
        })
    }
}

fn required(map: &HashMap<u32, Keycode>, keysym: u32, name: &str) -> Result<Keycode, String> {
    map.get(&keysym)
        .copied()
        .ok_or_else(|| format!("cannot find the {name} key in the keyboard mapping"))
}

fn optional(map: &HashMap<u32, Keycode>, keysym: u32) -> Keycode {
    map.get(&keysym).copied().unwrap_or(0)
}

/// One tick of keyboard movement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Plan {
    pub dx: i32,
    pub dy: i32,
    pub step: i32,
}

/// What the driver should do on this tick.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Action {
    pub move_to: Option<Plan>,
    /// A click is reported on the tick the key goes down, not while it is held.
    pub click: bool,
}

/// Decides what to do this tick and reports the click-key state for the next one.
///
/// `press_event` says the grab delivered a KeyPress for the click key during
/// this tick. A tap can be shorter than one tick, so the event queue, not the
/// polled key state, is what guarantees a fast press is never lost.
///
/// A click fires only when the key was not held on the previous tick, so holding
/// it produces one click rather than a stream from key auto-repeat.
pub fn action(
    keys: &[u8; 32],
    codes: &KeyCodes,
    config: &HotkeyConfig,
    click_held_before: bool,
    press_event: bool,
) -> (Action, bool) {
    let ctrl = pressed(keys, codes.ctrl_l) || pressed(keys, codes.ctrl_r);
    let super_key = pressed(keys, codes.super_l) || pressed(keys, codes.super_r);
    let click_held = ctrl && super_key && pressed(keys, codes.u);

    (
        Action {
            move_to: plan(keys, codes, config),
            click: (click_held || press_event) && !click_held_before,
        },
        click_held,
    )
}

/// Decides how far to move the pointer from the current keyboard state.
///
/// Movement needs Ctrl+Super and at least one of HJKL held; nothing is reported
/// otherwise, which makes the pointer stop on the very next tick after release.
/// Shift speeds the pointer up, Alt+Shift slows it down.
pub fn plan(keys: &[u8; 32], codes: &KeyCodes, config: &HotkeyConfig) -> Option<Plan> {
    let ctrl = pressed(keys, codes.ctrl_l) || pressed(keys, codes.ctrl_r);
    let super_key = pressed(keys, codes.super_l) || pressed(keys, codes.super_r);
    if !ctrl || !super_key {
        return None;
    }

    let dx = i32::from(pressed(keys, codes.l)) - i32::from(pressed(keys, codes.h));
    // The Y axis points down, so J moves down and K moves up.
    let dy = i32::from(pressed(keys, codes.j)) - i32::from(pressed(keys, codes.k));
    if dx == 0 && dy == 0 {
        return None;
    }

    let shift = pressed(keys, codes.shift_l) || pressed(keys, codes.shift_r);
    let alt = pressed(keys, codes.alt_l) || pressed(keys, codes.alt_r);
    let step = if shift && alt {
        config.slow_step
    } else if shift {
        config.fast_step
    } else {
        config.step
    };

    Some(Plan {
        dx,
        dy,
        step: i32::from(step),
    })
}

/// Reports whether the key with the given keycode is held right now.
pub fn pressed(keys: &[u8; 32], keycode: Keycode) -> bool {
    keycode > 0 && keys[usize::from(keycode) / 8] & (1 << (keycode % 8)) != 0
}

/// Grabs Ctrl+Super+HJKL so the keys reach the driver instead of the focused
/// window, and reports the held keys on demand.
pub struct Hotkeys<'a> {
    conn: &'a RustConnection,
    root: Window,
    codes: KeyCodes,
    config: HotkeyConfig,
    /// Registered (keycode, modifier mask) pairs, kept for ungrabbing.
    grabs: Vec<(Keycode, u16)>,
    /// Whether the click key was held on the previous tick, to fire once per press.
    click_held: bool,
}

impl<'a> Hotkeys<'a> {
    pub fn grab(
        conn: &'a RustConnection,
        screen: usize,
        config: HotkeyConfig,
    ) -> Result<Self, Box<dyn Error>> {
        let root = conn.setup().roots[screen].root;
        let keymap = keycodes(conn)?;
        let codes = KeyCodes::resolve(&keymap)?;

        let modifiers = modifier_masks(conn)?;
        let ctrl = mask_for(&modifiers, &[codes.ctrl_l, codes.ctrl_r]);
        let super_key = mask_for(&modifiers, &[codes.super_l, codes.super_r]);
        let shift = mask_for(&modifiers, &[codes.shift_l, codes.shift_r]);
        let alt = mask_for(&modifiers, &[codes.alt_l, codes.alt_r]);
        let lock = mask_for(&modifiers, &[optional(&keymap, KEYSYM_CAPS_LOCK)]);
        let num_lock = mask_for(&modifiers, &[optional(&keymap, KEYSYM_NUM_LOCK)]);

        if ctrl == 0 || super_key == 0 {
            return Err("cannot determine the Ctrl/Super modifier of this keyboard".into());
        }

        // Base combinations: Ctrl+Super, plus Shift and Alt+Shift for speed.
        let mut extras = BTreeSet::from([0]);
        if shift != 0 {
            extras.insert(shift);
            if alt != 0 {
                extras.insert(shift | alt);
            }
        }

        // CapsLock and NumLock must not break the grab, so every combination is
        // registered with and without them.
        let mut locks = BTreeSet::from([0]);
        if lock != 0 {
            locks.insert(lock);
        }
        if num_lock != 0 {
            locks.insert(num_lock);
        }
        if lock != 0 && num_lock != 0 {
            locks.insert(lock | num_lock);
        }

        let mut masks = BTreeSet::new();
        for extra in &extras {
            for held in &locks {
                masks.insert(ctrl | super_key | extra | held);
            }
        }

        // The click key needs no speed modifiers, only the plain chord.
        let base_masks: BTreeSet<u16> = locks.iter().map(|held| ctrl | super_key | held).collect();

        let mut grabs = Vec::new();
        for keycode in [codes.h, codes.j, codes.k, codes.l] {
            for &mask in &masks {
                grab(conn, root, keycode, mask, &mut grabs)?;
            }
        }
        for &mask in &base_masks {
            grab(conn, root, codes.u, mask, &mut grabs)?;
        }

        Ok(Self {
            conn,
            root,
            codes,
            config,
            grabs,
            click_held: false,
        })
    }

    /// Reads the keyboard state and returns what to do on this tick.
    pub fn poll(&mut self) -> Result<Action, Box<dyn Error>> {
        // Grabbed presses are queued for this client, nothing else reads them.
        // A tap can start and finish between two ticks, so the queued KeyPress
        // is what makes the click reliable; the rest is discarded.
        let mut press_event = false;
        while let Some(event) = self.conn.poll_for_event()? {
            if let x11rb::protocol::Event::KeyPress(press) = event {
                press_event |= press.detail == self.codes.u;
            }
        }

        let keys = xproto::query_keymap(self.conn)?.reply()?.keys;
        let (action, click_held) =
            action(&keys, &self.codes, &self.config, self.click_held, press_event);
        self.click_held = click_held;
        Ok(action)
    }
}

fn grab(
    conn: &RustConnection,
    root: Window,
    keycode: Keycode,
    mask: u16,
    grabs: &mut Vec<(Keycode, u16)>,
) -> Result<(), String> {
    xproto::grab_key(
        conn,
        false,
        root,
        mask.into(),
        keycode,
        GrabMode::ASYNC,
        GrabMode::ASYNC,
    )
    .map_err(|error| format!("cannot grab key {keycode}: {error}"))?
    .check()
    .map_err(|error| {
        format!(
            "cannot grab key {keycode} with modifiers {mask:#x}: {error}; \
             the combination may already be used by another application"
        )
    })?;
    grabs.push((keycode, mask));
    Ok(())
}

impl Drop for Hotkeys<'_> {
    fn drop(&mut self) {
        for &(keycode, mask) in &self.grabs {
            let _ = xproto::ungrab_key(self.conn, keycode, self.root, mask.into());
        }
        let _ = self.conn.flush();
    }
}

/// Maps every keysym of the current keyboard layout to its first keycode.
fn keycodes(conn: &RustConnection) -> Result<HashMap<u32, Keycode>, Box<dyn Error>> {
    let setup = conn.setup();
    let first = setup.min_keycode;
    let count = setup.max_keycode - first + 1;
    let reply = xproto::get_keyboard_mapping(conn, first, count)?.reply()?;

    let per_keycode = usize::from(reply.keysyms_per_keycode);
    if per_keycode == 0 {
        return Err("the X server reported an empty keyboard mapping".into());
    }

    let mut map = HashMap::new();
    for (index, &keysym) in reply.keysyms.iter().enumerate() {
        if keysym != 0 {
            map.entry(keysym).or_insert(first + (index / per_keycode) as u8);
        }
    }
    Ok(map)
}

/// Maps every keycode assigned to a modifier to that modifier's mask (as `u16`).
fn modifier_masks(conn: &RustConnection) -> Result<HashMap<Keycode, u16>, Box<dyn Error>> {
    let reply = xproto::get_modifier_mapping(conn)?.reply()?;
    let per_modifier = reply.keycodes.len() / 8;
    if per_modifier == 0 {
        return Err("the X server reported an empty modifier mapping".into());
    }

    let mut map = HashMap::new();
    for (index, keycodes) in reply.keycodes.chunks(per_modifier).take(8).enumerate() {
        for &keycode in keycodes {
            map.entry(keycode).or_insert(1u16 << index);
        }
    }
    Ok(map)
}

fn mask_for(modifiers: &HashMap<Keycode, u16>, codes: &[Keycode]) -> u16 {
    codes
        .iter()
        .find_map(|keycode| modifiers.get(keycode).copied())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const H: Keycode = 10;
    const J: Keycode = 11;
    const K: Keycode = 12;
    const L: Keycode = 13;
    const U: Keycode = 18;
    const CTRL: Keycode = 14;
    const SHIFT: Keycode = 15;
    const ALT: Keycode = 16;
    const SUPER: Keycode = 17;

    fn codes() -> KeyCodes {
        KeyCodes {
            h: H,
            j: J,
            k: K,
            l: L,
            u: U,
            ctrl_l: CTRL,
            ctrl_r: 0,
            shift_l: SHIFT,
            shift_r: 0,
            alt_l: ALT,
            alt_r: 0,
            super_l: SUPER,
            super_r: 0,
        }
    }

    fn config() -> HotkeyConfig {
        HotkeyConfig {
            enabled: true,
            step: 3,
            fast_step: 9,
            slow_step: 1,
        }
    }

    fn held(keycodes: &[Keycode]) -> [u8; 32] {
        let mut keys = [0u8; 32];
        for &keycode in keycodes {
            keys[usize::from(keycode) / 8] |= 1 << (keycode % 8);
        }
        keys
    }

    #[test]
    fn pressed_reads_the_right_bit() {
        let keys = held(&[H, L]);
        assert!(pressed(&keys, H));
        assert!(pressed(&keys, L));
        assert!(!pressed(&keys, J));
        assert!(!pressed(&keys, 0));

        let keys = held(&[255]);
        assert!(pressed(&keys, 255));
        assert!(!pressed(&keys, 254));
    }

    #[test]
    fn no_movement_without_ctrl_and_super() {
        assert_eq!(plan(&held(&[H]), &codes(), &config()), None);
        assert_eq!(plan(&held(&[CTRL, H]), &codes(), &config()), None);
        assert_eq!(plan(&held(&[SUPER, H]), &codes(), &config()), None);
    }

    #[test]
    fn no_movement_without_direction_keys() {
        assert_eq!(plan(&held(&[CTRL, SUPER]), &codes(), &config()), None);
    }

    #[test]
    fn hjkl_choose_the_direction() {
        let base = [CTRL, SUPER];
        let step = |keys: &[Keycode]| plan(&held(&[&base[..], keys].concat()), &codes(), &config());

        assert_eq!(step(&[H]).unwrap().dx, -1);
        assert_eq!(step(&[H]).unwrap().dy, 0);
        assert_eq!(step(&[L]).unwrap().dx, 1);
        assert_eq!(step(&[J]).unwrap().dy, 1);
        assert_eq!(step(&[K]).unwrap().dy, -1);
    }

    #[test]
    fn opposite_keys_cancel_out() {
        assert_eq!(plan(&held(&[CTRL, SUPER, H, L]), &codes(), &config()), None);
        assert_eq!(plan(&held(&[CTRL, SUPER, J, K]), &codes(), &config()), None);
    }

    #[test]
    fn shift_speeds_up_and_alt_shift_slows_down() {
        let base = [CTRL, SUPER, H];
        let step = |keys: &[Keycode]| plan(&held(&[&base[..], keys].concat()), &codes(), &config());

        assert_eq!(step(&[]).unwrap().step, 3);
        assert_eq!(step(&[SHIFT]).unwrap().step, 9);
        assert_eq!(step(&[SHIFT, ALT]).unwrap().step, 1);
    }

    #[test]
    fn diagonal_moves_on_both_axes() {
        let movement = plan(&held(&[CTRL, SUPER, H, J]), &codes(), &config()).unwrap();
        assert_eq!((movement.dx, movement.dy), (-1, 1));
    }

    /// Прогоняет один тик: `keys` — состояние на момент опроса,
    /// `press_event` — пришло ли KeyPress за этот тик.
    fn tick(keys: &[Keycode], press_event: bool, held_before: bool) -> (Action, bool) {
        action(&held(keys), &codes(), &config(), held_before, press_event)
    }

    #[test]
    fn click_fires_once_per_press() {
        let chord = [CTRL, SUPER, U];

        // Нажатие даёт клик один раз, удержание — нет.
        let (first, state) = tick(&chord, true, false);
        assert!(first.click);
        assert!(state);

        let (second, _) = tick(&chord, true, true);
        assert!(!second.click);

        // Отпускание сбрасывает состояние.
        let (third, state) = tick(&[CTRL, SUPER], false, true);
        assert!(!third.click);
        assert!(!state);

        // Повторное нажатие — новый клик.
        let (fourth, state) = tick(&chord, true, false);
        assert!(fourth.click);
        assert!(state);
    }

    #[test]
    fn fast_tap_is_not_lost() {
        // Клавиша отпущена к моменту опроса (нажатие короче тика), но событие
        // пришло — клик обязан состояться. Grab гарантирует, что chord был
        // удержан, поэтому состояние модификаторов здесь уже ни при чём.
        let (action, state) = tick(&[CTRL, SUPER], true, false);
        assert!(action.click);
        assert!(!state);

        // Отпущено вообще всё — клик всё равно проходит.
        let (action, _) = tick(&[], true, false);
        assert!(action.click);
    }

    #[test]
    fn click_needs_ctrl_and_super() {
        // Только путь по состоянию: KeyPress для U приходит лишь при активном
        // grab'е, а grab ставится на Ctrl+Super+U, так что без chord события
        // просто не бывает.
        let (a, _) = tick(&[U], false, false);
        assert!(!a.click);

        let (a, _) = tick(&[CTRL, U], false, false);
        assert!(!a.click);

        let (a, _) = tick(&[SUPER, U], false, false);
        assert!(!a.click);
    }

    #[test]
    fn click_does_not_produce_movement() {
        let (action, _) = tick(&[CTRL, SUPER, U], true, false);
        assert!(action.click);
        assert!(action.move_to.is_none());
    }

    #[test]
    fn click_and_move_work_together() {
        let (action, _) = tick(&[CTRL, SUPER, U, H], true, false);

        assert!(action.click);
        assert!(action.move_to.is_some());
        assert_eq!(action.move_to.unwrap().dx, -1);
    }
}
