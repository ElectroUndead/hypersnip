//! What a key means while a snip is being annotated, pure. The keys come from the keyboard hook (`snip::keys`), not from a focused
//! window (the overlay never takes the foreground), as a virtual-key code, the modifiers and, while text is being typed, the characters
//! the key makes in the layout of the program the user was in.

use super::model::Tool;

/// One key press, as the hook reports it.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct KeyInput {
    pub vk: u32,
    pub ctrl: bool,
    pub shift: bool,
    /// The characters it types (set only while text is being typed).
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Tool(Tool),
    Undo,
    Redo,
    Copy,
    Save,
    /// Enter: the snip's default action.
    Default,
    Delete,
    /// Escape: finishes typing, else deselects, else cancels.
    Escape,
    Type(String),
    Backspace,
    Newline,
    /// Enter while typing: the text is done.
    FinishText,
}

pub const VK_BACK: u32 = 0x08;
pub const VK_RETURN: u32 = 0x0D;
pub const VK_ESCAPE: u32 = 0x1B;
pub const VK_DELETE: u32 = 0x2E;

/// What `k` means. `typing`: a text is being typed (then letters are text, not tools).
pub fn command(k: &KeyInput, typing: bool) -> Option<Command> {
    let letter = if (0x41..=0x5A).contains(&k.vk) { char::from_u32(k.vk) } else { None };
    if k.ctrl {
        return match letter {
            Some('Z') if k.shift => Some(Command::Redo),
            Some('Z') => Some(Command::Undo),
            Some('Y') => Some(Command::Redo),
            Some('C') => Some(Command::Copy),
            Some('S') => Some(Command::Save),
            _ => None,
        };
    }
    match k.vk {
        VK_ESCAPE => return Some(Command::Escape),
        VK_RETURN if typing => return Some(if k.shift { Command::Newline } else { Command::FinishText }),
        VK_RETURN => return Some(Command::Default),
        _ => {}
    }
    if typing {
        return match k.vk {
            VK_BACK => Some(Command::Backspace),
            _ if !k.text.is_empty() => Some(Command::Type(k.text.clone())),
            _ => None,
        };
    }
    match k.vk {
        VK_DELETE | VK_BACK => Some(Command::Delete),
        _ => letter.and_then(Tool::of_letter).map(Command::Tool),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(vk: u32) -> KeyInput {
        KeyInput { vk, ..Default::default() }
    }
    fn ctrl(vk: u32, shift: bool) -> KeyInput {
        KeyInput { vk, ctrl: true, shift, ..Default::default() }
    }

    #[test]
    fn letters_pick_tools_when_nothing_is_being_typed() {
        for (vk, tool) in [(0x41, Tool::Arrow), (0x4C, Tool::Line), (0x52, Tool::Rect), (0x4F, Tool::Ellipse), (0x54, Tool::Text), (0x50, Tool::Pencil), (0x4D, Tool::Marker)] {
            assert_eq!(command(&key(vk), false), Some(Command::Tool(tool)));
        }
        for (vk, tool) in [(0x4E, Tool::Number), (0x42, Tool::Censor), (0x48, Tool::Spotlight), (0x43, Tool::Crop), (0x49, Tool::Picker), (0x53, Tool::Select)] {
            assert_eq!(command(&key(vk), false), Some(Command::Tool(tool)));
        }
        assert_eq!(command(&key(0x51), false), None, "Q is nothing");
        assert_eq!(command(&key(0x31), false), None);
    }

    #[test]
    fn while_typing_letters_are_text_and_the_editing_keys_work() {
        let a = KeyInput { vk: 0x41, text: "a".into(), ..Default::default() };
        assert_eq!(command(&a, true), Some(Command::Type("a".into())));
        assert_eq!(command(&key(VK_BACK), true), Some(Command::Backspace));
        assert_eq!(command(&key(VK_RETURN), true), Some(Command::FinishText));
        assert_eq!(command(&KeyInput { vk: VK_RETURN, shift: true, ..Default::default() }, true), Some(Command::Newline));
        assert_eq!(command(&key(VK_ESCAPE), true), Some(Command::Escape));
        assert_eq!(command(&key(VK_DELETE), true), None, "Delete does not remove the item being typed into");
        assert_eq!(command(&key(0x70), true), None, "a key that types nothing");
    }

    #[test]
    fn control_keys_work_while_typing_too() {
        assert_eq!(command(&ctrl(0x5A, false), true), Some(Command::Undo));
        assert_eq!(command(&ctrl(0x5A, true), false), Some(Command::Redo));
        assert_eq!(command(&ctrl(0x59, false), false), Some(Command::Redo));
        assert_eq!(command(&ctrl(0x43, false), false), Some(Command::Copy));
        assert_eq!(command(&ctrl(0x53, false), false), Some(Command::Save));
        assert_eq!(command(&ctrl(0x56, false), false), None, "Ctrl+V is not ours");
    }

    #[test]
    fn enter_is_the_default_action_and_delete_removes() {
        assert_eq!(command(&key(VK_RETURN), false), Some(Command::Default));
        assert_eq!(command(&key(VK_DELETE), false), Some(Command::Delete));
        assert_eq!(command(&key(VK_BACK), false), Some(Command::Delete));
        assert_eq!(command(&key(VK_ESCAPE), false), Some(Command::Escape));
    }
}
