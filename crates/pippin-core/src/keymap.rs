//! Platform-independent RFB X11 keysym mapping & modifier remapping.

/// What a local modifier key does on the Mac.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MacModifier {
    Control,
    Command,
    Option,
    /// Not sent at all.
    None,
}

/// One `--map` entry, e.g. `alt=cmd` or `right-alt=none`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Remap {
    key: LocalModifier,
    /// `None` for both sides.
    side: Option<Side>,
    to: MacModifier,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalModifier {
    Ctrl,
    Super,
    Alt,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

impl std::str::FromStr for Remap {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        let (from, to) = s.split_once('=').ok_or("expected KEY=MODIFIER, e.g. alt=cmd")?;
        let (from, to) = (from.trim().to_lowercase(), to.trim().to_lowercase());
        let (side, key) = match from.split_once('-') {
            Some(("left", k)) => (Some(Side::Left), k),
            Some(("right", k)) => (Some(Side::Right), k),
            _ => (None, from.as_str()),
        };
        let key = match key {
            "ctrl" => LocalModifier::Ctrl,
            "super" => LocalModifier::Super,
            "alt" => LocalModifier::Alt,
            _ => return Err(format!("unknown key `{from}`: use ctrl, super or alt, optionally with left- or right-")),
        };
        let to = match to.as_str() {
            "ctrl" => MacModifier::Control,
            "cmd" => MacModifier::Command,
            "option" => MacModifier::Option,
            "none" => MacModifier::None,
            _ => return Err(format!("unknown Mac modifier `{to}`: use ctrl, cmd, option or none")),
        };
        Ok(Self { key, side, to })
    }
}

/// What each local modifier key does on the Mac.
#[derive(Clone, Debug, Default)]
pub struct ModifierMap {
    remaps: Vec<Remap>,
}

impl ModifierMap {
    /// `remaps` take precedence over `swap_ctrl_cmd`.
    pub fn new(swap_ctrl_cmd: bool, remaps: &[Remap]) -> Self {
        let mut all = Vec::new();
        if swap_ctrl_cmd {
            all.push(Remap { key: LocalModifier::Ctrl, side: None, to: MacModifier::Command });
            all.push(Remap { key: LocalModifier::Super, side: None, to: MacModifier::Control });
        }
        all.extend_from_slice(remaps);
        Self { remaps: all }
    }

    /// An entry for one side beats one for both; otherwise the last wins.
    pub fn get(&self, key: LocalModifier, side: Side) -> MacModifier {
        let find = |s| self.remaps.iter().rev().find(|r| r.key == key && r.side == s);
        find(Some(side)).or_else(|| find(None)).map_or(
            match key {
                LocalModifier::Ctrl => MacModifier::Control,
                LocalModifier::Super => MacModifier::Command,
                LocalModifier::Alt => MacModifier::Option,
            },
            |r| r.to,
        )
    }

    /// Maps a local modifier + side directly to the RFB X11 keysym to send.
    pub fn map_modifier(&self, key: LocalModifier, side: Side) -> Option<u32> {
        mac_keysym(self.get(key, side), side)
    }
}

pub const XK_SHIFT_L: u32 = 0xffe1;
pub const XK_SHIFT_R: u32 = 0xffe2;
pub const XK_CONTROL_L: u32 = 0xffe3;
pub const XK_CONTROL_R: u32 = 0xffe4;
/// `Meta_L`/`Meta_R`: the host maps these to Option, not `Alt_L`/`Alt_R`,
/// which it also maps to Command.
pub const XK_META_L: u32 = 0xffe7;
pub const XK_META_R: u32 = 0xffe8;
pub const XK_SUPER_L: u32 = 0xffeb;
pub const XK_SUPER_R: u32 = 0xffec;

pub fn mac_keysym(to: MacModifier, side: Side) -> Option<u32> {
    Some(match (to, side) {
        (MacModifier::Control, Side::Left) => XK_CONTROL_L,
        (MacModifier::Control, Side::Right) => XK_CONTROL_R,
        (MacModifier::Command, Side::Left) => XK_SUPER_L,
        (MacModifier::Command, Side::Right) => XK_SUPER_R,
        (MacModifier::Option, Side::Left) => XK_META_L,
        (MacModifier::Option, Side::Right) => XK_META_R,
        (MacModifier::None, _) => return None,
    })
}

/// Keysym for a typed character: Latin-1 maps directly, everything else
/// uses the Unicode keysym range.
pub fn char_keysym(c: char) -> u32 {
    let cp = c as u32;
    match cp {
        0x20..=0x7e | 0xa0..=0xff => cp,
        _ => 0x0100_0000 | cp,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_bad_remaps() {
        for bad in ["", "alt", "alt=", "hyper=cmd", "middle-alt=cmd", "alt=shift"] {
            assert!(bad.parse::<Remap>().is_err(), "{bad:?} should be rejected");
        }
    }

    #[test]
    fn char_keysym_maps_ascii_latin1_and_unicode() {
        assert_eq!(char_keysym('a'), 0x61);
        assert_eq!(char_keysym('é'), 0xe9);
        assert_eq!(char_keysym('€'), 0x0100_20ac);
    }
}
