//! winit keys → X11 keysyms, which the host's RFB key handler expects.
//!
//! Printable keys are sent as the character the local layout produced, so
//! AZERTY/Dvorak etc. type what the user sees. On the Mac, Super is Command
//! and Meta (which the Alt key sends) is Option.

pub use pippin_core::keymap::{
    LocalModifier, MacModifier, ModifierMap, Remap, Side, XK_CONTROL_L, XK_CONTROL_R, XK_META_L, XK_META_R,
    XK_SHIFT_L, XK_SHIFT_R, XK_SUPER_L, XK_SUPER_R, char_keysym,
};
use winit::keyboard::{Key, KeyCode, NamedKey, PhysicalKey};

fn named_keysym(k: NamedKey) -> Option<u32> {
    use NamedKey::*;
    Some(match k {
        Escape => 0xff1b,
        Tab => 0xff09,
        Backspace => 0xff08,
        Enter => 0xff0d,
        Space => 0x20,
        Delete => 0xffff,
        Insert => 0xff63,
        Home => 0xff50,
        End => 0xff57,
        PageUp => 0xff55,
        PageDown => 0xff56,
        ArrowLeft => 0xff51,
        ArrowUp => 0xff52,
        ArrowRight => 0xff53,
        ArrowDown => 0xff54,
        CapsLock => 0xffe5,
        Help => 0xff6a,
        PrintScreen => 0xff61,
        F1 => 0xffbe,
        F2 => 0xffbf,
        F3 => 0xffc0,
        F4 => 0xffc1,
        F5 => 0xffc2,
        F6 => 0xffc3,
        F7 => 0xffc4,
        F8 => 0xffc5,
        F9 => 0xffc6,
        F10 => 0xffc7,
        F11 => 0xffc8,
        F12 => 0xffc9,
        F13 => 0xffca,
        F14 => 0xffcb,
        F15 => 0xffcc,
        F16 => 0xffcd,
        F17 => 0xffce,
        F18 => 0xffcf,
        F19 => 0xffd0,
        F20 => 0xffd1,
        _ => return None,
    })
}

/// The local modifier at a physical position (left/right matters to the host).
fn local_modifier(code: KeyCode) -> Option<(LocalModifier, Side)> {
    Some(match code {
        KeyCode::ControlLeft => (LocalModifier::Ctrl, Side::Left),
        KeyCode::ControlRight => (LocalModifier::Ctrl, Side::Right),
        KeyCode::SuperLeft => (LocalModifier::Super, Side::Left),
        KeyCode::SuperRight => (LocalModifier::Super, Side::Right),
        KeyCode::AltLeft => (LocalModifier::Alt, Side::Left),
        KeyCode::AltRight => (LocalModifier::Alt, Side::Right),
        _ => return None,
    })
}

/// Keypad keys, sent as their main-keyboard equivalents so they work the
/// same regardless of NumLock handling on either side.
fn keypad_keysym(code: KeyCode) -> Option<u32> {
    Some(match code {
        KeyCode::NumpadEnter => 0xff0d,
        _ => return None,
    })
}

/// Maps a key event to a keysym. `logical` should be the key without
/// modifiers applied when a shortcut modifier (Ctrl/Alt/Super) is held, so
/// e.g. Ctrl+C sends `c` rather than a control character.
pub fn keysym(physical: PhysicalKey, logical: &Key, map: &ModifierMap) -> Option<u32> {
    if let PhysicalKey::Code(code) = physical {
        if let Some((key, side)) = local_modifier(code) {
            return map.map_modifier(key, side);
        }
        match code {
            KeyCode::ShiftLeft => return Some(XK_SHIFT_L),
            KeyCode::ShiftRight => return Some(XK_SHIFT_R),
            _ => {}
        }
        if let Some(ks) = keypad_keysym(code) {
            return Some(ks);
        }
    }
    match logical {
        Key::Named(n) => named_keysym(*n),
        Key::Character(s) => {
            let mut chars = s.chars();
            let c = chars.next()?;
            // Multi-character strings (ligatures, compose results) have no
            // single keysym.
            chars.next().is_none().then(|| char_keysym(c))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(swap: bool, entries: &str) -> ModifierMap {
        let remaps: Vec<Remap> = entries.split(',').map(|e| e.parse().unwrap()).collect();
        ModifierMap::new(swap, &remaps)
    }

    fn sent(map: &ModifierMap, code: KeyCode, named: NamedKey) -> Option<u32> {
        keysym(PhysicalKey::Code(code), &Key::Named(named), map)
    }

    #[test]
    fn remaps_modifiers() {
        let m = map(false, "ctrl=cmd, Super=ctrl,alt=cmd");
        assert_eq!(sent(&m, KeyCode::ControlLeft, NamedKey::Control), Some(XK_SUPER_L));
        assert_eq!(sent(&m, KeyCode::SuperRight, NamedKey::Super), Some(XK_CONTROL_R));
        assert_eq!(sent(&m, KeyCode::AltLeft, NamedKey::Alt), Some(XK_SUPER_L));
        assert_eq!(sent(&m, KeyCode::ShiftRight, NamedKey::Shift), Some(XK_SHIFT_R));
    }

    #[test]
    fn one_side_beats_both_in_any_order() {
        for entries in ["right-alt=none,alt=cmd", "alt=cmd,right-alt=none"] {
            let m = map(false, entries);
            assert_eq!(sent(&m, KeyCode::AltLeft, NamedKey::Alt), Some(XK_SUPER_L));
            assert_eq!(sent(&m, KeyCode::AltRight, NamedKey::AltGraph), None);
        }
    }

    #[test]
    fn map_beats_swap_ctrl_cmd() {
        let m = map(true, "super=option");
        assert_eq!(sent(&m, KeyCode::ControlLeft, NamedKey::Control), Some(XK_SUPER_L));
        assert_eq!(sent(&m, KeyCode::SuperLeft, NamedKey::Super), Some(XK_META_L));
    }

    #[test]
    fn maps_keys() {
        let plain = &ModifierMap::default();
        let swap = &ModifierMap::new(true, &[]);
        let p = PhysicalKey::Code(KeyCode::KeyA);
        assert_eq!(keysym(p, &Key::Character("a".into()), plain), Some(0x61));
        assert_eq!(keysym(p, &Key::Character("é".into()), plain), Some(0xe9));
        assert_eq!(keysym(p, &Key::Character("€".into()), plain), Some(0x0100_20ac));
        assert_eq!(keysym(p, &Key::Named(NamedKey::Enter), plain), Some(0xff0d));
        let ctrl = PhysicalKey::Code(KeyCode::ControlLeft);
        assert_eq!(keysym(ctrl, &Key::Named(NamedKey::Control), plain), Some(XK_CONTROL_L));
        assert_eq!(keysym(ctrl, &Key::Named(NamedKey::Control), swap), Some(XK_SUPER_L));
        let alt = PhysicalKey::Code(KeyCode::AltLeft);
        assert_eq!(keysym(alt, &Key::Named(NamedKey::Alt), plain), Some(XK_META_L));
        let super_key = PhysicalKey::Code(KeyCode::SuperLeft);
        assert_eq!(keysym(super_key, &Key::Named(NamedKey::Super), plain), Some(XK_SUPER_L));
        assert_eq!(keysym(super_key, &Key::Named(NamedKey::Super), swap), Some(XK_CONTROL_L));
    }
}
