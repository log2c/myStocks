//! 读取物理按键，而非 GUI 框架经过平台映射的 modifier 状态。
use crate::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Modifier {
    Control,
    Shift,
    Alt,
    Command,
}
impl std::str::FromStr for Modifier {
    type Err = Error;
    fn from_str(input: &str) -> Result<Self> {
        match input.trim().to_ascii_lowercase().as_str() {
            "ctrl" | "control" => Ok(Self::Control),
            "shift" => Ok(Self::Shift),
            "alt" | "option" => Ok(Self::Alt),
            "command" | "cmd" | "meta" | "super" | "win" => Ok(Self::Command),
            _ => Err(Error::invalid(
                "modifier",
                format!("unknown physical modifier {input:?}"),
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ModifierState {
    pub left_control: bool,
    pub right_control: bool,
    pub left_shift: bool,
    pub right_shift: bool,
    pub left_alt: bool,
    pub right_alt: bool,
    /// macOS Command / Windows Logo key，绝不与 Control 合并。
    pub left_command: bool,
    pub right_command: bool,
}
impl ModifierState {
    pub fn is_pressed(&self, modifier: Modifier) -> bool {
        match modifier {
            Modifier::Control => self.left_control || self.right_control,
            Modifier::Shift => self.left_shift || self.right_shift,
            Modifier::Alt => self.left_alt || self.right_alt,
            Modifier::Command => self.left_command || self.right_command,
        }
    }
}

pub fn physical_state() -> Result<ModifierState> {
    #[cfg(target_os = "macos")]
    {
        use objc2_core_graphics::{CGEventSource, CGEventSourceStateID};
        let pressed =
            |code| CGEventSource::key_state(CGEventSourceStateID::CombinedSessionState, code);
        Ok(ModifierState {
            left_control: pressed(0x3b),
            right_control: pressed(0x3e),
            left_shift: pressed(0x38),
            right_shift: pressed(0x3c),
            left_alt: pressed(0x3a),
            right_alt: pressed(0x3d),
            left_command: pressed(0x37),
            right_command: pressed(0x36),
        })
    }
    #[cfg(windows)]
    {
        Ok(windows::state())
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    Err(Error::unsupported("physical modifier state"))
}

pub fn is_pressed(modifier: Modifier) -> Result<bool> {
    Ok(physical_state()?.is_pressed(modifier))
}

/// Hold shortcuts end as soon as any required modifier is released, even when
/// the native hotkey backend has not yet emitted its primary-key release.
pub fn shortcut_modifiers_pressed(shortcut: &str) -> Result<bool> {
    let shortcut = shortcut.parse::<crate::hotkey::Shortcut>()?;
    Ok(shortcut_modifiers_match(
        shortcut.as_str(),
        physical_state()?,
    ))
}

fn shortcut_modifiers_match(shortcut: &str, state: ModifierState) -> bool {
    let mut tokens = shortcut.split('+').peekable();
    while let Some(token) = tokens.next() {
        if tokens.peek().is_none() {
            break;
        }
        let modifier = match token {
            "control" => Modifier::Control,
            "alt" => Modifier::Alt,
            "shift" => Modifier::Shift,
            "meta" => Modifier::Command,
            _ => return false,
        };
        if !state.is_pressed(modifier) {
            return false;
        }
    }
    true
}

/// 鼠标拖拽期间应持续捕获，其他时间只在启用且 modifier 未按下时穿透。
pub fn should_passthrough(
    enabled: bool,
    activation: Modifier,
    state: ModifierState,
    dragging: bool,
) -> bool {
    enabled && !dragging && !state.is_pressed(activation)
}

#[cfg(windows)]
mod windows {
    use super::ModifierState;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
    fn pressed(code: VIRTUAL_KEY) -> bool {
        // SAFETY: GetAsyncKeyState 只读取指定虚拟键的状态，不注入输入或保存指针。
        unsafe { GetAsyncKeyState(code as i32) as u16 & 0x8000 != 0 }
    }
    pub(super) fn state() -> ModifierState {
        ModifierState {
            left_control: pressed(VK_LCONTROL),
            right_control: pressed(VK_RCONTROL),
            left_shift: pressed(VK_LSHIFT),
            right_shift: pressed(VK_RSHIFT),
            left_alt: pressed(VK_LMENU),
            right_alt: pressed(VK_RMENU),
            left_command: pressed(VK_LWIN),
            right_command: pressed(VK_RWIN),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn held_shortcut_ends_when_any_required_modifier_is_released() {
        let held = ModifierState {
            left_control: true,
            right_shift: true,
            ..Default::default()
        };
        assert!(shortcut_modifiers_match("control+shift+Space", held));
        assert!(!shortcut_modifiers_match(
            "control+shift+Space",
            ModifierState {
                left_control: false,
                ..held
            }
        ));
        assert!(!shortcut_modifiers_match(
            "control+shift+Space",
            ModifierState {
                right_shift: false,
                ..held
            }
        ));
        assert!(!shortcut_modifiers_match("meta+shift+Space", held));
        assert!(shortcut_modifiers_match("F8", ModifierState::default()));
    }

    #[test]
    fn command_does_not_activate_control_passthrough() {
        let state = ModifierState {
            left_command: true,
            ..Default::default()
        };
        assert!(!state.is_pressed(Modifier::Control));
        assert!(state.is_pressed(Modifier::Command));
        assert!(should_passthrough(true, Modifier::Control, state, false));
        assert!(!should_passthrough(true, Modifier::Command, state, false));
        assert!(!should_passthrough(true, Modifier::Control, state, true));
    }
}
