//! Linux shortcut matching. Never change the key event sent to the PTY.

use winit::keyboard::{Key, KeyCode, KeyLocation, ModifiersState, PhysicalKey};

use crate::config::BindingKey;

/// Choose one keycode for the existing multi-action dispatch. Scancode bindings
/// are dispatched separately, so a matching scancode suppresses keycode lookup.
pub(super) fn resolve(
    key: Key,
    location: KeyLocation,
    physical: PhysicalKey,
    mods: ModifiersState,
    is_bound: impl Fn(&BindingKey) -> bool,
) -> Option<BindingKey> {
    let ascii_letter = match &key {
        Key::Character(ch) => matches!(ch.as_bytes(), [c] if c.is_ascii_alphabetic()),
        _ => false,
    };
    let logical = BindingKey::Keycode { key, location: location.into() };
    if !mods.intersects(ModifiersState::CONTROL | ModifiersState::ALT | ModifiersState::SUPER) {
        return Some(logical);
    }

    if is_bound(&BindingKey::Scancode(physical)) {
        return None;
    }

    let Some(letter) = qwerty_letter(physical) else {
        // A layout can also put an ASCII letter on a punctuation key.
        return (!ascii_letter).then_some(logical);
    };

    if !ascii_letter && is_bound(&logical) {
        return Some(logical);
    }

    Some(BindingKey::Keycode { key: Key::Character(letter.into()), location: location.into() })
}

fn qwerty_letter(physical: PhysicalKey) -> Option<&'static str> {
    let PhysicalKey::Code(code) = physical else { return None };
    Some(match code {
        KeyCode::KeyA => "a",
        KeyCode::KeyB => "b",
        KeyCode::KeyC => "c",
        KeyCode::KeyD => "d",
        KeyCode::KeyE => "e",
        KeyCode::KeyF => "f",
        KeyCode::KeyG => "g",
        KeyCode::KeyH => "h",
        KeyCode::KeyI => "i",
        KeyCode::KeyJ => "j",
        KeyCode::KeyK => "k",
        KeyCode::KeyL => "l",
        KeyCode::KeyM => "m",
        KeyCode::KeyN => "n",
        KeyCode::KeyO => "o",
        KeyCode::KeyP => "p",
        KeyCode::KeyQ => "q",
        KeyCode::KeyR => "r",
        KeyCode::KeyS => "s",
        KeyCode::KeyT => "t",
        KeyCode::KeyU => "u",
        KeyCode::KeyV => "v",
        KeyCode::KeyW => "w",
        KeyCode::KeyX => "x",
        KeyCode::KeyY => "y",
        KeyCode::KeyZ => "z",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn character(ch: &str) -> BindingKey {
        BindingKey::Keycode {
            key: Key::Character(ch.into()),
            location: KeyLocation::Standard.into(),
        }
    }

    fn resolve_char(
        ch: &str,
        code: KeyCode,
        mods: ModifiersState,
        bound: &[BindingKey],
    ) -> Option<BindingKey> {
        resolve(Key::Character(ch.into()), KeyLocation::Standard, code.into(), mods, |key| {
            bound.contains(key)
        })
    }

    #[test]
    fn shortcuts_follow_us_positions() {
        let ctrl_shift = ModifiersState::CONTROL | ModifiersState::SHIFT;
        for (layout, code, logical, expected) in [
            ("US", KeyCode::KeyW, "w", "w"),
            ("RU", KeyCode::KeyW, "ц", "w"),
            ("DE", KeyCode::KeyY, "z", "y"),
            ("FR", KeyCode::KeyW, "z", "w"),
            ("GR", KeyCode::KeyW, "σ", "w"),
            ("Dvorak", KeyCode::KeyW, "<", "w"),
        ] {
            let input = resolve_char(logical, code, ctrl_shift, &[]);
            assert_eq!(input, Some(character(expected)), "{layout}");
        }
    }

    #[test]
    fn explicit_bindings_take_precedence() {
        let mods = ModifiersState::SUPER;
        let scan = BindingKey::Scancode(KeyCode::KeyV.into());
        let bindings = [character("v"), character("м"), scan];
        assert_eq!(resolve_char("м", KeyCode::KeyV, mods, &bindings), None);
        assert_eq!(resolve_char("м", KeyCode::KeyV, mods, &bindings[..2]), Some(character("м")));
        assert_eq!(resolve_char("м", KeyCode::KeyV, mods, &bindings[..1]), Some(character("v")));
    }

    #[test]
    fn moved_ascii_letters_do_not_trigger_their_original_bindings() {
        let mods = ModifiersState::ALT;
        let bound = [character("w")];
        assert_eq!(resolve_char("w", KeyCode::KeyZ, mods, &bound), Some(character("z")));
        assert_eq!(resolve_char("w", KeyCode::Comma, mods, &bound), None);
    }

    #[test]
    fn plain_and_shift_only_bindings_remain_logical() {
        for mods in [ModifiersState::empty(), ModifiersState::SHIFT] {
            assert_eq!(resolve_char("h", KeyCode::KeyJ, mods, &[]), Some(character("h")));
            assert_eq!(resolve_char("@", KeyCode::KeyQ, mods, &[]), Some(character("@")));
        }
    }
}
