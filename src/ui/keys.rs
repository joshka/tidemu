// SPDX-License-Identifier: MIT OR Apache-2.0
//! Radio keys and the host keyboard bindings shared by every front end.

use crate::board::{RAW_ROW, ROW_GND};

/// A physical control on the radio.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RadioKey {
    D0, D1, D2, D3, D4, D5, D6, D7, D8, D9,
    Star, Hash,
    Menu, Up, Down, Exit,
    /// Large side PTT.
    PttA,
    /// Small side PTT.
    PttB,
    /// TD-H3 flashlight key; on the H8, side key 1 (P3.3, slot 2; also named `side1`).
    Light,
    /// H8 top key (P3.4, slot 1). No TD-H3 counterpart.
    Top,
    /// H8 side key 2 (P3.2, slot 3). No TD-H3 counterpart.
    Side2,
    /// External PTT on the jack (P1.1, only seen while UART1 is off).
    Jack,
    /// H8 round front keys beside the speaker grille, top to bottom VFO/MR, BL, A/B (FCC 2AWL3-TDH8
    /// external photo p.1). They sit on the P3.0 column: A/B = code 0x19 and BL (Bluetooth) = 0x18
    /// [seen in emulation]; VFO/MR = 0x17 [inferred from the key order].
    /// Raw H8 matrix positions, so they mean nothing on other boards.
    VfoMr,
    Bt,
    Ab,
}

impl RadioKey {
    pub const ALL: [RadioKey; 25] = [
        RadioKey::D0, RadioKey::D1, RadioKey::D2, RadioKey::D3, RadioKey::D4,
        RadioKey::D5, RadioKey::D6, RadioKey::D7, RadioKey::D8, RadioKey::D9,
        RadioKey::Star, RadioKey::Hash, RadioKey::Menu, RadioKey::Up, RadioKey::Down,
        RadioKey::Exit, RadioKey::PttA, RadioKey::PttB, RadioKey::Light, RadioKey::Jack,
        RadioKey::Top, RadioKey::Side2, RadioKey::VfoMr, RadioKey::Bt, RadioKey::Ab,
    ];

    /// The keypad as it sits on the radio, top to bottom, `None` = no key in that slot. The rows
    /// follow the key matrix: MENU ▲ EXIT, ▼ under ▲, 1–9, * 0 #.
    pub const KEYPAD: [[Option<RadioKey>; 3]; 6] = [
        [Some(RadioKey::Menu), Some(RadioKey::Up), Some(RadioKey::Exit)],
        [None, Some(RadioKey::Down), None],
        [Some(RadioKey::D1), Some(RadioKey::D2), Some(RadioKey::D3)],
        [Some(RadioKey::D4), Some(RadioKey::D5), Some(RadioKey::D6)],
        [Some(RadioKey::D7), Some(RadioKey::D8), Some(RadioKey::D9)],
        [Some(RadioKey::Star), Some(RadioKey::D0), Some(RadioKey::Hash)],
    ];

    /// TD-H3 side controls (drawn beside the keypad); `Status::side_keys` has the board's own list.
    pub const SIDE: [RadioKey; 4] = [RadioKey::PttA, RadioKey::PttB, RadioKey::Light, RadioKey::Jack];
    /// H8 side controls: PTT (P1.1), top, side 1, side 2, jack.
    pub const SIDE_H8: [RadioKey; 5] = [RadioKey::PttA, RadioKey::Top, RadioKey::Light, RadioKey::Side2, RadioKey::Jack];

    /// Matrix position (row index or ROW_GND, column index); None for the jack PTT.
    /// Matrix from docs/hardware.md (rows P0.0..P0.3, P2.6, P2.7; columns P2.3..P2.5).
    pub fn matrix(self) -> Option<(usize, usize)> {
        use RadioKey::*;
        Some(match self {
            Menu => (3, 2), Up => (3, 1), Exit => (3, 0), Down => (2, 1),
            D1 => (1, 2), D2 => (1, 1), D3 => (1, 0),
            D4 => (0, 2), D5 => (0, 1), D6 => (0, 0),
            D7 => (5, 2), D8 => (5, 1), D9 => (5, 0),
            Star => (4, 2), D0 => (4, 1), Hash => (4, 0),
            PttA => (ROW_GND, 0), PttB => (ROW_GND, 1), Light => (ROW_GND, 2),
            // Logical columns past the H3's three: only boards whose key_map places them react.
            Top => (ROW_GND, 3), Side2 => (ROW_GND, 4),
            // Raw H8 positions (board.rs raw_key: m3.0, m2.0, m1.0).
            VfoMr => (RAW_ROW + 3, 0), Bt => (RAW_ROW + 2, 0), Ab => (RAW_ROW + 1, 0),
            Jack => return None,
        })
    }

    /// Short label for buttons.
    pub fn label(self) -> &'static str {
        use RadioKey::*;
        match self {
            D0 => "0", D1 => "1", D2 => "2", D3 => "3", D4 => "4",
            D5 => "5", D6 => "6", D7 => "7", D8 => "8", D9 => "9",
            Star => "*", Hash => "#", Menu => "MENU", Up => "▲", Down => "▼", Exit => "EXIT",
            PttA => "PTT-A", PttB => "PTT-B", Light => "LIGHT", Jack => "JACK",
            Top => "TOP", Side2 => "SIDE2", VfoMr => "V/M", Bt => "BL", Ab => "A/B",
        }
    }

    /// Scenario / CLI name (as accepted by `--keys` and `.scn` files).
    pub fn name(self) -> &'static str {
        use RadioKey::*;
        match self {
            D0 => "0", D1 => "1", D2 => "2", D3 => "3", D4 => "4",
            D5 => "5", D6 => "6", D7 => "7", D8 => "8", D9 => "9",
            Star => "star", Hash => "hash", Menu => "menu", Up => "up", Down => "down", Exit => "exit",
            PttA => "ptta", PttB => "pttb", Light => "light", Jack => "jack",
            Top => "top", Side2 => "side2", VfoMr => "vfomr", Bt => "bt", Ab => "ab",
        }
    }

    /// Parse a scenario / CLI name.
    pub fn from_name(s: &str) -> Option<RadioKey> {
        let s = match s {
            "*" => "star",
            "#" => "hash",
            "ptt" => "ptta",
            "flashlight" | "side1" => "light",
            // Stock key slots 1–3 (EEPROM 0x0C90–0x0C92).
            "slot1" => "top",
            "slot2" => "light",
            "slot3" => "side2",
            "bluetooth" => "bt",
            "vfo-ab" => "ab",
            other => other,
        };
        RadioKey::ALL.iter().copied().find(|k| k.name() == s)
    }
}

/// A host key, independent of the UI toolkit. Front ends map their own key events onto this.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostKey {
    Char(char),
    Enter,
    Escape,
    Backspace,
    Up,
    Down,
    Space,
}

/// Radio key bindings: (host key, radio key, help text). The one table both front ends use.
pub const KEYBINDINGS: &[(HostKey, RadioKey, &str)] = &[
    (HostKey::Char('0'), RadioKey::D0, "0"),
    (HostKey::Char('1'), RadioKey::D1, "1"),
    (HostKey::Char('2'), RadioKey::D2, "2"),
    (HostKey::Char('3'), RadioKey::D3, "3"),
    (HostKey::Char('4'), RadioKey::D4, "4"),
    (HostKey::Char('5'), RadioKey::D5, "5"),
    (HostKey::Char('6'), RadioKey::D6, "6"),
    (HostKey::Char('7'), RadioKey::D7, "7"),
    (HostKey::Char('8'), RadioKey::D8, "8"),
    (HostKey::Char('9'), RadioKey::D9, "9"),
    (HostKey::Char('*'), RadioKey::Star, "*"),
    (HostKey::Char('#'), RadioKey::Hash, "#"),
    (HostKey::Char('m'), RadioKey::Menu, "m / Enter = Menu"),
    (HostKey::Enter, RadioKey::Menu, ""),
    (HostKey::Escape, RadioKey::Exit, "Esc / Backspace = Exit"),
    (HostKey::Backspace, RadioKey::Exit, ""),
    (HostKey::Up, RadioKey::Up, "↑ = Up"),
    (HostKey::Down, RadioKey::Down, "↓ = Down"),
    (HostKey::Space, RadioKey::PttA, "Space = PTT-A"),
    (HostKey::Char('b'), RadioKey::PttB, "b = PTT-B"),
    (HostKey::Char('f'), RadioKey::Light, "f = Flashlight"),
    (HostKey::Char('j'), RadioKey::Jack, "j = jack PTT"),
];

/// Emulator commands bound to host keys (not radio keys): (host key, command, help).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Quit,
    Pause,
    Slower,
    Faster,
    PowerCycle,
    Screenshot,
    ToggleSignal,
}

pub const COMMAND_BINDINGS: &[(HostKey, Command, &str)] = &[
    (HostKey::Char('q'), Command::Quit, "q = quit"),
    (HostKey::Char('p'), Command::Pause, "p = pause"),
    (HostKey::Char('['), Command::Slower, "[ / ] = speed"),
    (HostKey::Char(']'), Command::Faster, ""),
    (HostKey::Char('R'), Command::PowerCycle, "R = power cycle"),
    (HostKey::Char('s'), Command::Screenshot, "s = screenshot"),
    (HostKey::Char('g'), Command::ToggleSignal, "g = signal on/off"),
];

pub fn radio_key_for(k: HostKey) -> Option<RadioKey> {
    KEYBINDINGS.iter().find(|(h, _, _)| *h == k).map(|(_, r, _)| *r)
}

pub fn command_for(k: HostKey) -> Option<Command> {
    COMMAND_BINDINGS.iter().find(|(h, _, _)| *h == k).map(|(_, c, _)| *c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bindings_dont_collide() {
        for (h, _, _) in KEYBINDINGS {
            assert!(command_for(*h).is_none(), "{h:?} is both a radio key and a command");
        }
    }

    #[test]
    fn names_round_trip() {
        for k in RadioKey::ALL {
            assert_eq!(RadioKey::from_name(k.name()), Some(k));
        }
    }
}
