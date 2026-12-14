//! 全局热键。创建/注册/注销/轮询须在 UI 主线程及其原生事件循环上执行。
//! 控制键采用物理含义：Ctrl=Control，Command/Cmd/Meta=Command/Windows 键。
//! 旧 Qt PortableText 可显式通过 normalize_legacy_qt_shortcut 迁移。
use crate::{Error, Result, threading::MainThread};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    str::FromStr,
};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum HotkeyAction {
    ToggleWindow,
    TogglePrivacy,
    PeekPrivacy,
    ToggleMarketBreadth,
    SwitchGroup(usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HotkeyBinding {
    pub shortcut: String,
    pub actions: Vec<HotkeyAction>,
}
impl HotkeyBinding {
    pub fn new(shortcut: impl Into<String>, action: HotkeyAction) -> Self {
        Self {
            shortcut: shortcut.into(),
            actions: vec![action],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistrationStatus {
    pub binding: HotkeyBinding,
    pub registered: bool,
    pub hotkey_id: Option<u32>,
    /// 包括解析、重复、系统冲突和不支持平台的原始错误；失败不删除之前成功的注册。
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyState {
    Pressed,
    Released,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HotkeyEvent {
    pub action: HotkeyAction,
    pub state: HotkeyState,
    pub shortcut: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Shortcut {
    normalized: String,
}
impl Shortcut {
    pub fn as_str(&self) -> &str {
        &self.normalized
    }
}
impl std::fmt::Display for Shortcut {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.normalized)
    }
}
impl FromStr for Shortcut {
    type Err = Error;
    fn from_str(input: &str) -> Result<Self> {
        let input = input.trim();
        if input.is_empty() {
            return Err(Error::invalid("shortcut", "empty shortcut"));
        }
        let tokens: Vec<_> = input.split('+').map(str::trim).collect();
        let mut modifiers = [false; 4];
        let mut key = None;
        for token in tokens {
            if token.is_empty() {
                return Err(Error::invalid("shortcut", "empty token"));
            }
            if key.is_some() {
                return Err(Error::invalid(
                    "shortcut",
                    "modifiers must precede exactly one key",
                ));
            }
            let modifier = match token.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => Some(0),
                "alt" | "option" => Some(1),
                "shift" => Some(2),
                "command" | "cmd" | "meta" | "super" | "win" | "windows" => Some(3),
                "cmdorctrl" | "commandorcontrol" | "commandorctrl" | "cmdorcontrol" => {
                    Some(if cfg!(target_os = "macos") { 3 } else { 0 })
                }
                _ => None,
            };
            if let Some(index) = modifier {
                if modifiers[index] {
                    return Err(Error::invalid("shortcut", "duplicate modifier"));
                }
                modifiers[index] = true;
            } else {
                key = Some(normalize_key(token)?);
            }
        }
        let key =
            key.ok_or_else(|| Error::invalid("shortcut", "a non-modifier key is required"))?;
        let mut normalized = String::new();
        for (enabled, label) in modifiers
            .into_iter()
            .zip(["control+", "alt+", "shift+", "meta+"])
        {
            if enabled {
                normalized.push_str(label);
            }
        }
        normalized.push_str(&key);
        Ok(Self { normalized })
    }
}

fn normalize_key(raw: &str) -> Result<String> {
    let key = raw.to_ascii_uppercase();
    let key = key
        .strip_prefix("KEY")
        .filter(|s| s.len() == 1)
        .unwrap_or(&key);
    let key = key
        .strip_prefix("DIGIT")
        .filter(|s| s.len() == 1)
        .unwrap_or(key);
    if key.len() == 1 && key.as_bytes()[0].is_ascii_alphanumeric() {
        return Ok(key.to_owned());
    }
    if let Some(number) = key.strip_prefix('F').and_then(|s| s.parse::<u8>().ok())
        && (1..=24).contains(&number)
    {
        return Ok(format!("F{number}"));
    }
    let normalized = match key {
        "ESC" | "ESCAPE" => "Escape",
        "RETURN" | "ENTER" => "Enter",
        "SPACE" => "Space",
        "TAB" => "Tab",
        "BACKSPACE" => "Backspace",
        "DELETE" | "DEL" => "Delete",
        "INSERT" | "INS" => "Insert",
        "HOME" => "Home",
        "END" => "End",
        "PAGEUP" | "PGUP" => "PageUp",
        "PAGEDOWN" | "PGDOWN" | "PGDN" => "PageDown",
        "UP" | "ARROWUP" => "ArrowUp",
        "DOWN" | "ARROWDOWN" => "ArrowDown",
        "LEFT" | "ARROWLEFT" => "ArrowLeft",
        "RIGHT" | "ARROWRIGHT" => "ArrowRight",
        "-" | "MINUS" => "Minus",
        "=" | "EQUAL" => "Equal",
        "," | "COMMA" => "Comma",
        "." | "PERIOD" => "Period",
        "/" | "SLASH" => "Slash",
        ";" | "SEMICOLON" => "Semicolon",
        "'" | "QUOTE" => "Quote",
        "`" | "BACKQUOTE" => "Backquote",
        "\\" | "BACKSLASH" => "Backslash",
        "[" | "BRACKETLEFT" => "BracketLeft",
        "]" | "BRACKETRIGHT" => "BracketRight",
        "NUMPADADD" | "NUMPLUS" => "NumpadAdd",
        "NUMPADSUBTRACT" => "NumpadSubtract",
        "NUMPADMULTIPLY" => "NumpadMultiply",
        "NUMPADDIVIDE" => "NumpadDivide",
        "NUMPADDECIMAL" => "NumpadDecimal",
        "NUMPADENTER" => "NumpadEnter",
        _ if key.starts_with("NUMPAD") && key.len() == 7 && key.as_bytes()[6].is_ascii_digit() => {
            return Ok(format!("Numpad{}", &key[6..]));
        }
        _ => {
            return Err(Error::invalid(
                "shortcut",
                format!("unsupported key {raw:?}"),
            ));
        }
    };
    Ok(normalized.into())
}

/// Qt 在 macOS 把 Ctrl 映射为 Command、Meta 映射为物理 Control；仅旧配置迁移调用。
pub fn normalize_legacy_qt_shortcut(input: &str, macos: bool) -> Result<String> {
    if !macos {
        return Ok(input.parse::<Shortcut>()?.to_string());
    }
    let tokens = input
        .split('+')
        .map(|token| match token.trim().to_ascii_lowercase().as_str() {
            "ctrl" | "control" => "Command".to_owned(),
            "meta" => "Control".to_owned(),
            _ => token.trim().to_owned(),
        })
        .collect::<Vec<_>>();
    Ok(tokens.join("+").parse::<Shortcut>()?.to_string())
}

/// 原实现按分组栏视觉顺序分配 F1..F10；logical 0 表示“所有”。
pub fn group_bindings(
    prefix: &str,
    custom_group_count: usize,
    all_position: usize,
) -> Vec<HotkeyBinding> {
    if prefix.trim().is_empty() || custom_group_count == 0 {
        return Vec::new();
    }
    let all = all_position.min(custom_group_count);
    (0..custom_group_count.saturating_add(1).min(10))
        .map(|visual| {
            let logical = if visual == all {
                0
            } else if visual < all {
                visual + 1
            } else {
                visual
            };
            HotkeyBinding::new(
                format!("{}+F{}", prefix.trim(), visual + 1),
                HotkeyAction::SwitchGroup(logical),
            )
        })
        .collect()
}

trait Backend {
    fn register(&mut self, shortcut: &Shortcut) -> Result<u32>;
    fn unregister(&mut self, id: u32) -> Result<()>;
    fn try_recv(&mut self) -> Option<(u32, HotkeyState)>;
}

struct Registry<B> {
    backend: B,
    bindings: HashMap<u32, (Shortcut, HotkeyBinding)>,
    statuses: Vec<RegistrationStatus>,
    pending: VecDeque<HotkeyEvent>,
    /// A held shortcut dispatches one Pressed edge; Released rearms it.
    pressed: HashSet<u32>,
}
impl<B: Backend> Registry<B> {
    fn new(backend: B) -> Self {
        Self {
            backend,
            bindings: HashMap::new(),
            statuses: Vec::new(),
            pending: VecDeque::new(),
            pressed: HashSet::new(),
        }
    }
    fn register(&mut self, binding: HotkeyBinding) -> RegistrationStatus {
        let result = (|| {
            if binding.actions.is_empty() {
                return Err(Error::invalid(
                    "hotkey actions",
                    "at least one action is required",
                ));
            }
            let parsed: Shortcut = binding.shortcut.parse()?;
            if self
                .bindings
                .values()
                .any(|(existing, _)| existing == &parsed)
            {
                return Err(Error::native(
                    "register global hotkey",
                    format!("{} is already registered by this application", parsed),
                ));
            }
            let id = self.backend.register(&parsed)?;
            self.bindings.insert(id, (parsed, binding.clone()));
            Ok(id)
        })();
        let status = match result {
            Ok(id) => RegistrationStatus {
                binding,
                registered: true,
                hotkey_id: Some(id),
                error: None,
            },
            Err(error) => RegistrationStatus {
                binding,
                registered: false,
                hotkey_id: None,
                error: Some(error.to_string()),
            },
        };
        self.statuses.push(status.clone());
        status
    }
    fn unregister_all(&mut self) -> Vec<RegistrationStatus> {
        let ids = self.bindings.keys().copied().collect::<Vec<_>>();
        let mut failures = Vec::new();
        for id in ids {
            match self.backend.unregister(id) {
                Ok(()) => {
                    self.bindings.remove(&id);
                    self.pressed.remove(&id);
                }
                Err(error) => {
                    let binding = self.bindings[&id].1.clone();
                    let status = RegistrationStatus {
                        binding,
                        registered: true,
                        hotkey_id: Some(id),
                        error: Some(error.to_string()),
                    };
                    self.statuses.push(status.clone());
                    failures.push(status);
                }
            }
        }
        self.pending.clear();
        failures
    }
    fn try_recv(&mut self) -> Option<HotkeyEvent> {
        if let Some(event) = self.pending.pop_front() {
            return Some(event);
        }
        while let Some((id, state)) = self.backend.try_recv() {
            if let Some((_, binding)) = self.bindings.get(&id) {
                match state {
                    HotkeyState::Pressed if !self.pressed.insert(id) => continue,
                    HotkeyState::Released => {
                        self.pressed.remove(&id);
                    }
                    HotkeyState::Pressed => {}
                }
                for action in &binding.actions {
                    self.pending.push_back(HotkeyEvent {
                        action: action.clone(),
                        state,
                        shortcut: binding.shortcut.clone(),
                    });
                }
                if let Some(event) = self.pending.pop_front() {
                    return Some(event);
                }
            }
        }
        None
    }
}

pub struct HotkeyManager {
    registry: Registry<NativeBackend>,
    _thread: MainThread,
}

impl HotkeyManager {
    pub fn new(thread: &MainThread) -> Result<Self> {
        thread.check("create global hotkey manager")?;
        Ok(Self {
            registry: Registry::new(NativeBackend::new()?),
            _thread: thread.clone(),
        })
    }
    /// 每次尝试都追加 statuses；单项失败不回滚/覆盖成功的其他热键。
    pub fn register(&mut self, binding: HotkeyBinding) -> RegistrationStatus {
        self.registry.register(binding)
    }
    pub fn register_groups(
        &mut self,
        prefix: &str,
        custom_group_count: usize,
        all_position: usize,
    ) -> Vec<RegistrationStatus> {
        group_bindings(prefix, custom_group_count, all_position)
            .into_iter()
            .map(|b| self.register(b))
            .collect()
    }
    /// 与旧版一致：相同主窗/大盘热键只注册一次，按顺序分发两个 action。
    pub fn register_application(&mut self, toggle: &str, breadth: &str) -> Vec<RegistrationStatus> {
        let mut bindings = Vec::new();
        if !toggle.trim().is_empty() {
            bindings.push(HotkeyBinding::new(
                toggle.trim(),
                HotkeyAction::ToggleWindow,
            ));
        }
        if !breadth.trim().is_empty() {
            let same = toggle
                .parse::<Shortcut>()
                .ok()
                .zip(breadth.parse::<Shortcut>().ok())
                .is_some_and(|(a, b)| a == b);
            if same {
                bindings[0].actions.push(HotkeyAction::ToggleMarketBreadth);
            } else {
                bindings.push(HotkeyBinding::new(
                    breadth.trim(),
                    HotkeyAction::ToggleMarketBreadth,
                ));
            }
        }
        bindings.into_iter().map(|b| self.register(b)).collect()
    }
    pub fn statuses(&self) -> &[RegistrationStatus] {
        &self.registry.statuses
    }
    pub fn try_recv(&mut self) -> Option<HotkeyEvent> {
        self.registry.try_recv()
    }
    pub fn drain(&mut self) -> Vec<HotkeyEvent> {
        std::iter::from_fn(|| self.try_recv()).collect()
    }
    pub fn unregister_all(&mut self) -> Vec<RegistrationStatus> {
        self.registry.unregister_all()
    }
}
impl Drop for HotkeyManager {
    fn drop(&mut self) {
        for failure in self.registry.unregister_all() {
            tracing::error!(error = ?failure.error, shortcut = %failure.binding.shortcut, "failed to unregister global hotkey");
        }
    }
}

#[cfg(any(target_os = "macos", windows))]
struct NativeBackend {
    manager: global_hotkey::GlobalHotKeyManager,
    hotkeys: HashMap<u32, global_hotkey::hotkey::HotKey>,
}
#[cfg(any(target_os = "macos", windows))]
static MANAGER_EXISTS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(any(target_os = "macos", windows))]
impl NativeBackend {
    fn new() -> Result<Self> {
        use std::sync::atomic::Ordering;
        if MANAGER_EXISTS
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Err(Error::native(
                "create global hotkey manager",
                "one process-wide manager is already active",
            ));
        }
        match global_hotkey::GlobalHotKeyManager::new() {
            Ok(manager) => {
                while global_hotkey::GlobalHotKeyEvent::receiver()
                    .try_recv()
                    .is_ok()
                {}
                Ok(Self {
                    manager,
                    hotkeys: HashMap::new(),
                })
            }
            Err(error) => {
                MANAGER_EXISTS.store(false, Ordering::Release);
                Err(Error::native("create global hotkey manager", error))
            }
        }
    }
}
#[cfg(any(target_os = "macos", windows))]
impl Backend for NativeBackend {
    fn register(&mut self, shortcut: &Shortcut) -> Result<u32> {
        let hotkey = shortcut
            .as_str()
            .parse::<global_hotkey::hotkey::HotKey>()
            .map_err(|e| Error::native("parse global hotkey", e))?;
        self.manager
            .register(hotkey)
            .map_err(|e| Error::native("register global hotkey", e))?;
        self.hotkeys.insert(hotkey.id(), hotkey);
        Ok(hotkey.id())
    }
    fn unregister(&mut self, id: u32) -> Result<()> {
        let hotkey = *self
            .hotkeys
            .get(&id)
            .ok_or_else(|| Error::invalid("hotkey id", "not registered"))?;
        self.manager
            .unregister(hotkey)
            .map_err(|e| Error::native("unregister global hotkey", e))?;
        self.hotkeys.remove(&id);
        Ok(())
    }
    fn try_recv(&mut self) -> Option<(u32, HotkeyState)> {
        global_hotkey::GlobalHotKeyEvent::receiver()
            .try_recv()
            .ok()
            .map(|event| {
                (
                    event.id,
                    match event.state {
                        global_hotkey::HotKeyState::Pressed => HotkeyState::Pressed,
                        global_hotkey::HotKeyState::Released => HotkeyState::Released,
                    },
                )
            })
    }
}
#[cfg(any(target_os = "macos", windows))]
impl Drop for NativeBackend {
    fn drop(&mut self) {
        MANAGER_EXISTS.store(false, std::sync::atomic::Ordering::Release);
    }
}
#[cfg(not(any(target_os = "macos", windows)))]
struct NativeBackend;
#[cfg(not(any(target_os = "macos", windows)))]
impl NativeBackend {
    fn new() -> Result<Self> {
        Err(Error::unsupported("global hotkeys"))
    }
}
#[cfg(not(any(target_os = "macos", windows)))]
impl Backend for NativeBackend {
    fn register(&mut self, _: &Shortcut) -> Result<u32> {
        Err(Error::unsupported("global hotkeys"))
    }
    fn unregister(&mut self, _: u32) -> Result<()> {
        Err(Error::unsupported("global hotkeys"))
    }
    fn try_recv(&mut self) -> Option<(u32, HotkeyState)> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[derive(Default)]
    struct Mock {
        next: u32,
        events: VecDeque<(u32, HotkeyState)>,
        unregister_fail: bool,
    }
    impl Backend for Mock {
        fn register(&mut self, key: &Shortcut) -> Result<u32> {
            if key.as_str().contains("F2") {
                return Err(Error::native(
                    "register mock",
                    "owned by another application",
                ));
            }
            self.next += 1;
            Ok(self.next)
        }
        fn unregister(&mut self, _: u32) -> Result<()> {
            if self.unregister_fail {
                Err(Error::native("unregister mock", "failure"))
            } else {
                Ok(())
            }
        }
        fn try_recv(&mut self) -> Option<(u32, HotkeyState)> {
            self.events.pop_front()
        }
    }
    #[test]
    fn physical_control_and_command_are_distinct() {
        assert_ne!(
            "Ctrl+A".parse::<Shortcut>().unwrap(),
            "Cmd+A".parse::<Shortcut>().unwrap()
        );
        assert_eq!(
            " Ctrl + Shift + a ".parse::<Shortcut>().unwrap().as_str(),
            "control+shift+A"
        );
        assert_eq!(
            normalize_legacy_qt_shortcut("Ctrl+Meta+A", true).unwrap(),
            "control+meta+A"
        );
        for invalid in [
            "",
            "Ctrl",
            "Ctrl++A",
            "Ctrl+A+Shift",
            "Ctrl+Ctrl+A",
            "F25",
            "Ctrl+A,B",
        ] {
            assert!(invalid.parse::<Shortcut>().is_err(), "{invalid}");
        }
    }
    #[test]
    fn visual_groups_map_all_position_and_cap_at_f10() {
        let b = group_bindings("Alt", 3, 1);
        assert_eq!(
            b.iter().map(|b| b.actions[0].clone()).collect::<Vec<_>>(),
            vec![
                HotkeyAction::SwitchGroup(1),
                HotkeyAction::SwitchGroup(0),
                HotkeyAction::SwitchGroup(2),
                HotkeyAction::SwitchGroup(3)
            ]
        );
        assert_eq!(group_bindings("Alt", 100, 2).len(), 10);
        assert!(group_bindings("", 10, 0).is_empty());
        assert!(group_bindings("Alt", 0, 0).is_empty());
    }
    #[test]
    fn conflicts_are_retained_without_removing_good_registrations() {
        let mut registry = Registry::new(Mock::default());
        assert!(
            registry
                .register(HotkeyBinding::new("Alt+F1", HotkeyAction::ToggleWindow))
                .registered
        );
        assert!(
            !registry
                .register(HotkeyBinding::new(
                    "Alt+F2",
                    HotkeyAction::ToggleMarketBreadth
                ))
                .registered
        );
        assert!(
            !registry
                .register(HotkeyBinding::new("Alt+F1", HotkeyAction::SwitchGroup(1)))
                .registered
        );
        assert_eq!(registry.bindings.len(), 1);
        assert_eq!(registry.statuses.len(), 3);
        assert!(
            registry.statuses[1]
                .error
                .as_ref()
                .unwrap()
                .contains("owned by another")
        );
        registry.backend.events.push_back((1, HotkeyState::Pressed));
        assert_eq!(
            registry.try_recv().unwrap().action,
            HotkeyAction::ToggleWindow
        );
    }
    #[test]
    fn peek_binding_collision_never_dispatches_a_second_meaning() {
        let mut registry = Registry::new(Mock::default());
        assert!(
            registry
                .register(HotkeyBinding::new(
                    "Ctrl+Shift+Space",
                    HotkeyAction::TogglePrivacy
                ))
                .registered
        );
        let peek = registry.register(HotkeyBinding::new(
            "Control+Shift+Space",
            HotkeyAction::PeekPrivacy,
        ));
        assert!(!peek.registered);
        assert!(
            peek.error
                .as_deref()
                .unwrap()
                .contains("already registered")
        );
        assert_eq!(registry.bindings.len(), 1);
        registry.backend.events.push_back((1, HotkeyState::Pressed));
        let event = registry.try_recv().unwrap();
        assert_eq!(event.action, HotkeyAction::TogglePrivacy);
        assert!(registry.try_recv().is_none());
    }

    #[test]
    fn privacy_press_autorepeat_waits_for_release_and_unregister_clears_latch() {
        let mut registry = Registry::new(Mock::default());
        registry.register(HotkeyBinding::new(
            "Ctrl+Shift+H",
            HotkeyAction::TogglePrivacy,
        ));
        registry.backend.events.extend([
            (1, HotkeyState::Pressed),
            (1, HotkeyState::Pressed),
            (1, HotkeyState::Pressed),
            (1, HotkeyState::Released),
            (1, HotkeyState::Pressed),
        ]);
        let events: Vec<_> = std::iter::from_fn(|| registry.try_recv()).collect();
        assert_eq!(
            events.iter().map(|event| event.state).collect::<Vec<_>>(),
            [
                HotkeyState::Pressed,
                HotkeyState::Released,
                HotkeyState::Pressed,
            ]
        );
        assert!(
            events
                .iter()
                .all(|event| event.action == HotkeyAction::TogglePrivacy)
        );
        assert_eq!(registry.pressed.len(), 1);
        assert!(registry.unregister_all().is_empty());
        assert!(registry.pressed.is_empty());
        // A late native event from an unregistered binding must be ignored.
        registry.backend.events.push_back((1, HotkeyState::Pressed));
        assert!(registry.try_recv().is_none());
    }

    #[test]
    fn repeat_latches_are_per_binding_and_shared_actions_dispatch_once_per_edge() {
        let mut registry = Registry::new(Mock::default());
        registry.register(HotkeyBinding {
            shortcut: "Ctrl+A".into(),
            actions: vec![
                HotkeyAction::ToggleWindow,
                HotkeyAction::ToggleMarketBreadth,
            ],
        });
        registry.register(HotkeyBinding::new(
            "Ctrl+Shift+H",
            HotkeyAction::TogglePrivacy,
        ));
        registry.backend.events.extend([
            (1, HotkeyState::Pressed),
            (1, HotkeyState::Pressed),
            (2, HotkeyState::Pressed),
            (2, HotkeyState::Pressed),
            (2, HotkeyState::Released),
            (1, HotkeyState::Pressed),
            (2, HotkeyState::Pressed),
        ]);
        let actions: Vec<_> = std::iter::from_fn(|| registry.try_recv())
            .filter(|event| event.state == HotkeyState::Pressed)
            .map(|event| event.action)
            .collect();
        assert_eq!(
            actions,
            [
                HotkeyAction::ToggleWindow,
                HotkeyAction::ToggleMarketBreadth,
                HotkeyAction::TogglePrivacy,
                HotkeyAction::TogglePrivacy
            ]
        );
    }

    #[test]
    fn shared_shortcut_dispatches_all_actions_and_unregister_failures_remain_visible() {
        let mut registry = Registry::new(Mock::default());
        registry.register(HotkeyBinding {
            shortcut: "Ctrl+A".into(),
            actions: vec![
                HotkeyAction::ToggleWindow,
                HotkeyAction::ToggleMarketBreadth,
            ],
        });
        registry.backend.events.push_back((1, HotkeyState::Pressed));
        assert_eq!(
            registry.try_recv().unwrap().action,
            HotkeyAction::ToggleWindow
        );
        assert_eq!(
            registry.try_recv().unwrap().action,
            HotkeyAction::ToggleMarketBreadth
        );
        registry.backend.unregister_fail = true;
        assert_eq!(registry.unregister_all().len(), 1);
        assert_eq!(registry.bindings.len(), 1);
    }
}
