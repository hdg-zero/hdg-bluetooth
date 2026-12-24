//! Nature d'un appareil, d'après sa classe (BR/EDR) ou son apparence (LE).

/// Nom d'icône freedesktop correspondant à une classe d'appareil BR/EDR.
#[must_use]
pub fn icon_from_class(class: u32) -> Option<&'static str> {
    let minor = (class >> 2) & 0x3F;
    match (class >> 8) & 0x1F {
        1 => Some("computer"),
        2 => Some(if matches!(minor, 4) { "modem" } else { "phone" }),
        3 => Some("network-wireless"),
        4 => match minor {
            1 | 2 => Some("audio-headset"),
            6 => Some("audio-headphones"),
            4 => Some("audio-input-microphone"),
            11..=13 => Some("camera-video"),
            14 | 15 => Some("video-display"),
            _ => Some("audio-card"),
        },
        5 => match (class >> 6) & 0x03 {
            1 | 3 => Some("input-keyboard"),
            2 => Some(if minor & 0x0F == 5 { "input-tablet" } else { "input-mouse" }),
            _ => match minor & 0x0F {
                1 | 2 => Some("input-gaming"),
                _ => None,
            },
        },
        6 if class & 0x80 != 0 => Some("printer"),
        6 if class & 0x20 != 0 => Some("camera-photo"),
        _ => None,
    }
}

/// Nom d'icône freedesktop correspondant à une apparence GAP.
#[must_use]
pub fn icon_from_appearance(appearance: u16) -> Option<&'static str> {
    match appearance >> 6 {
        0x01 => Some("phone"),
        0x02 => Some("computer"),
        0x05 => Some("video-display"),
        0x0A => Some("multimedia-player"),
        0x0B => Some("scanner"),
        0x0F => match appearance & 0x3F {
            1 => Some("input-keyboard"),
            2 => Some("input-mouse"),
            3 | 4 => Some("input-gaming"),
            5 => Some("input-tablet"),
            _ => None,
        },
        0x21 => Some("audio-card"),
        0x25 => Some(if appearance & 0x3F == 2 { "audio-headset" } else { "audio-headphones" }),
        _ => None,
    }
}

/// Un clavier demande un code saisi au clavier pendant l'appairage.
#[must_use]
pub fn is_keyboard(class: u32) -> bool {
    (class >> 8) & 0x1F == 5 && class & 0x40 != 0
}

/// Anciens appareils sans clavier ni écran, dont le code est presque toujours `0000`.
#[must_use]
pub fn uses_fixed_pin(class: u32) -> bool {
    match (class >> 8) & 0x1F {
        4 => true,
        5 => class & 0x40 == 0,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons() {
        assert_eq!(icon_from_class(0x24_0404), Some("audio-headset"));
        assert_eq!(icon_from_class(0x24_0418), Some("audio-headphones"));
        assert_eq!(icon_from_class(0x00_2540), Some("input-keyboard"));
        assert_eq!(icon_from_class(0x00_2580), Some("input-mouse"));
        assert_eq!(icon_from_class(0x5A_020C), Some("phone"));
        assert_eq!(icon_from_class(0), None);
        assert_eq!(icon_from_appearance(961), Some("input-keyboard"));
        assert_eq!(icon_from_appearance(962), Some("input-mouse"));
        assert!(is_keyboard(0x2540) && !is_keyboard(0x2580));
        assert!(uses_fixed_pin(0x24_0404) && !uses_fixed_pin(0x2540));
    }
}
