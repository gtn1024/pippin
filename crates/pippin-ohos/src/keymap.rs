//! HarmonyOS key codes → RFB X11 keysyms.

use std::collections::HashMap;

use pippin_core::keymap::{
    LocalModifier, ModifierMap, Side, XK_SHIFT_L, XK_SHIFT_R, char_keysym,
};
use pippin_core::session::Session;

fn held(pressed: &HashMap<i32, u32>, ks: u32) -> bool {
    pressed.values().any(|&v| v == ks)
}

#[derive(Default)]
pub struct KeyTracker {
    pressed: HashMap<i32, u32>,
}

impl KeyTracker {
    pub fn handle(
        &mut self,
        session: &Session,
        pressed_down: bool,
        key_code: i32,
        shift: bool,
        shortcut: bool,
        unicode: u32,
        map: &ModifierMap,
    ) {
        if !pressed_down {
            if let Some(ks) = self.pressed.remove(&key_code)
                && !held(&self.pressed, ks)
            {
                session.key(false, ks);
            }
            return;
        }
        let Some(ks) = to_keysym(key_code, shift, shortcut, unicode, map) else {
            return;
        };
        if let Some(prev) = self.pressed.insert(key_code, ks)
            && prev != ks
            && !held(&self.pressed, prev)
        {
            session.key(false, prev);
        }
        session.key(true, ks);
    }

    pub fn release_all(&mut self, session: &Session) {
        for (_, ks) in self.pressed.drain() {
            session.key(false, ks);
        }
    }
}

fn to_keysym(
    code: i32,
    shift: bool,
    shortcut: bool,
    unicode: u32,
    map: &ModifierMap,
) -> Option<u32> {
    match code {
        2072 => return map.map_modifier(LocalModifier::Ctrl, Side::Left),
        2073 => return map.map_modifier(LocalModifier::Ctrl, Side::Right),
        2076 => return map.map_modifier(LocalModifier::Super, Side::Left),
        2077 => return map.map_modifier(LocalModifier::Super, Side::Right),
        2045 => return map.map_modifier(LocalModifier::Alt, Side::Left),
        2046 => return map.map_modifier(LocalModifier::Alt, Side::Right),
        2047 => return Some(XK_SHIFT_L),
        2048 => return Some(XK_SHIFT_R),
        _ => {}
    }

    if let Some(ks) = special_keysym(code) {
        return Some(ks);
    }

    // Printable ASCII / Unicode: when Ctrl/Alt/Meta shortcut is active, send
    // the base unshifted character so e.g. Ctrl+C sends 'c' (0x63).
    if !shortcut
        && unicode >= 0x20
        && unicode != 0x7f
        && let Some(c) = char::from_u32(unicode)
        && !c.is_control()
    {
        return Some(char_keysym(c));
    }

    ascii_keysym(code, shift && !shortcut)
}

fn special_keysym(code: i32) -> Option<u32> {
    Some(match code {
        2070 => 0xff1b, // Escape
        2049 => 0xff09, // Tab
        2055 => 0xff08, // Backspace (KEY_DEL in OHOS)
        2054 | 2119 => 0xff0d, // Enter / NumpadEnter
        2050 => 0x20,   // Space
        2071 => 0xffff, // ForwardDel
        2083 => 0xff63, // Insert
        2081 => 0xff50, // Home
        2082 => 0xff57, // End
        2068 => 0xff55, // PageUp
        2069 => 0xff56, // PageDown
        2014 => 0xff51, // ArrowLeft
        2012 => 0xff52, // ArrowUp
        2015 => 0xff53, // ArrowRight
        2013 => 0xff54, // ArrowDown
        2074 => 0xffe5, // CapsLock
        2079 => 0xff61, // SysRq / PrintScreen
        2090..=2101 => 0xffbe + (code - 2090) as u32, // F1..=F12
        _ => return None,
    })
}

fn ascii_keysym(code: i32, shift: bool) -> Option<u32> {
    let ch = match code {
        2000..=2009 => {
            let unshifted = [')', '!', '@', '#', '$', '%', '^', '&', '*', '('];
            if shift {
                unshifted[(code - 2000) as usize]
            } else {
                (b'0' + (code - 2000) as u8) as char
            }
        }
        2017..=2042 => {
            let base = if shift { b'A' } else { b'a' };
            (base + (code - 2017) as u8) as char
        }
        2043 => if shift { '<' } else { ',' },
        2044 => if shift { '>' } else { '.' },
        2056 => if shift { '~' } else { '`' },
        2057 => if shift { '_' } else { '-' },
        2058 => if shift { '+' } else { '=' },
        2059 => if shift { '{' } else { '[' },
        2060 => if shift { '}' } else { ']' },
        2061 => if shift { '|' } else { '\\' },
        2062 => if shift { ':' } else { ';' },
        2063 => if shift { '"' } else { '\'' },
        2064 => if shift { '?' } else { '/' },
        2065 => '@',
        2066 => '+',
        2103..=2112 => (b'0' + (code - 2103) as u8) as char,
        2113 => '/',
        2114 => '*',
        2115 => '-',
        2116 => '+',
        2117 => '.',
        2118 => ',',
        2120 => '=',
        _ => return None,
    };
    Some(char_keysym(ch))
}
