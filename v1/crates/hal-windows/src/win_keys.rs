//! Complete Windows Virtual-Key table and live Win32 `SendInput` injector.

use remotehub_core::model::MouseAction;

/// Map canonical 10RemoteHub key name to Win32 Virtual-Key code (`VK_*`).
pub fn win_vk_code(name: &str) -> Option<(u16, bool /* extended */)> {
    if name.len() == 1 {
        let b = name.as_bytes()[0];
        if b.is_ascii_lowercase() {
            return Some((0x41 + u16::from(b - b'a'), false));
        }
        if b.is_ascii_digit() {
            return Some((0x30 + u16::from(b - b'0'), false));
        }
    }
    if let Some(rest) = name.strip_prefix('f') {
        if let Ok(n) = rest.parse::<u16>() {
            if (1..=24).contains(&n) {
                return Some((0x70 + (n - 1), false));
            }
        }
    }
    let pair = match name {
        "-" => (0xBD, false),
        "=" => (0xBB, false),
        "[" => (0xDB, false),
        "]" => (0xDD, false),
        "\\" => (0xDC, false),
        ";" => (0xBA, false),
        "'" => (0xDE, false),
        "," => (0xBC, false),
        "." => (0xBE, false),
        "/" => (0xBF, false),
        "`" => (0xC0, false),
        "backspace" => (0x08, false),
        "tab" => (0x09, false),
        "enter" => (0x0D, false),
        "num_enter" => (0x0D, true),
        "shift" => (0x10, false),
        "ctrl" => (0x11, false),
        "alt" => (0x12, false),
        "pause" => (0x13, false),
        "caps_lock" => (0x14, false),
        "rshift" => (0xA1, false), // VK_RSHIFT
        "rctrl" => (0xA3, true),   // VK_RCONTROL
        "ralt" => (0xA5, true),    // VK_RMENU
        "rcmd" => (0x5C, true),    // VK_RWIN
        "esc" => (0x1B, false),
        "space" => (0x20, false),
        "pageup" => (0x21, true),
        "pagedown" => (0x22, true),
        "end" => (0x23, true),
        "home" => (0x24, true),
        "left" => (0x25, true),
        "up" => (0x26, true),
        "right" => (0x27, true),
        "down" => (0x28, true),
        "print_screen" => (0x2C, true),
        "insert" => (0x2D, true),
        "delete" => (0x2E, true),
        "cmd" => (0x5B, true), // VK_LWIN
        "menu" => (0x5D, true),
        "num_0" => (0x60, false),
        "num_1" => (0x61, false),
        "num_2" => (0x62, false),
        "num_3" => (0x63, false),
        "num_4" => (0x64, false),
        "num_5" => (0x65, false),
        "num_6" => (0x66, false),
        "num_7" => (0x67, false),
        "num_8" => (0x68, false),
        "num_9" => (0x69, false),
        "num_mul" => (0x6A, false),
        "num_add" => (0x6B, false),
        "num_sub" => (0x6D, false),
        "num_dec" => (0x6E, false),
        "num_div" => (0x6F, true),
        "num_lock" => (0x90, true),
        "scroll_lock" => (0x91, false),
        _ => return None,
    };
    Some(pair)
}

pub fn win_media_vk(op: &str) -> Option<u16> {
    match op {
        "mute" => Some(0xAD),
        "volume_down" => Some(0xAE),
        "volume_up" => Some(0xAF),
        "next_track" => Some(0xB0),
        "previous_track" => Some(0xB1),
        "play_pause" => Some(0xB3),
        _ => None,
    }
}

/// Given an ordered batch of `(key, is_down)` events where `SendInput` only injected the first
/// `sent` items (`sent < batch.len()`), compute every key that was pressed without a matching
/// release, in reverse press order, so callers can issue best-effort key-up events and prevent
/// stuck modifiers.
pub fn keys_needing_release_after_partial_send<T: Copy + PartialEq>(
    batch: &[(T, bool)],
    sent: usize,
) -> Vec<T> {
    let accepted = sent.min(batch.len());
    let mut pressed: Vec<T> = Vec::new();
    for &(key, is_down) in &batch[..accepted] {
        if is_down {
            pressed.push(key);
        } else if let Some(pos) = pressed.iter().rposition(|k| *k == key) {
            pressed.remove(pos);
        }
    }
    pressed.reverse();
    pressed
}

#[cfg(target_os = "windows")]
mod native {
    use super::*;
    use std::mem::size_of;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    /// Tracks whether `Alt` is held via `send_keys` (e.g. App Switcher) so `tap_keys(["tab"])`
    /// honours the v0.3.2 `Alt down -> 70ms settle -> Tab down -> 25ms hold -> Tab up` timing
    /// instead of firing a 0-ms single-batch SendInput that Windows 10/11 frequently drops.
    static ALT_HELD: AtomicBool = AtomicBool::new(false);
    static LAST_ALT_DOWN: Mutex<Option<Instant>> = Mutex::new(None);
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
        KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP,
        MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN,
        MOUSEEVENTF_RIGHTUP, MAPVK_VK_TO_VSC, MOUSEEVENTF_WHEEL, MOUSEINPUT, MapVirtualKeyW,
        SendInput,
    };

    fn send_inputs_checked(inputs: &[INPUT]) -> Result<(), (usize, String)> {
        if inputs.is_empty() {
            return Ok(());
        }
        let sent =
            unsafe { SendInput(inputs.len() as u32, inputs.as_ptr(), size_of::<INPUT>() as i32) };
        if sent == 0 {
            return Err((
                0,
                "无法发送按键（可能目标窗口具有更高权限，请以管理员身份运行或切换窗口）"
                    .to_string(),
            ));
        }
        if (sent as usize) < inputs.len() {
            return Err((
                sent as usize,
                format!(
                    "组合键仅部分注入（{sent}/{}），已尝试释放已按下按键",
                    inputs.len()
                ),
            ));
        }
        Ok(())
    }

    fn send_inputs(inputs: &[INPUT]) -> Result<(), String> {
        send_inputs_checked(inputs).map_err(|(_, msg)| msg)
    }

    fn best_effort_release_keys(keys: &[(u16, bool)]) {
        if keys.is_empty() {
            return;
        }
        let ups: Vec<INPUT> = keys
            .iter()
            .map(|&(vk, ext)| key_input(vk, ext, false))
            .collect();
        unsafe {
            SendInput(ups.len() as u32, ups.as_ptr(), size_of::<INPUT>() as i32);
        }
    }

    fn key_input(vk: u16, extended: bool, down: bool) -> INPUT {
        let mut flags = 0u32;
        if extended {
            flags |= KEYEVENTF_EXTENDEDKEY;
        }
        if !down {
            flags |= KEYEVENTF_KEYUP;
        }
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    // Real keyboards report a scan code too; apps and IMEs that read it from
                    // the key message otherwise see 0.
                    wScan: unsafe { MapVirtualKeyW(u32::from(vk), MAPVK_VK_TO_VSC) } as u16,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        }
    }

    /// Audit P2-11: remember which keys were pressed via WinUHid so key-up uses the same channel
    /// that originally pressed the key (preventing stuck keys if WinUHid reconnects or drops mid-hold).
    static WINUHID_HELD_KEYS: std::sync::LazyLock<Mutex<std::collections::HashSet<String>>> =
        std::sync::LazyLock::new(|| Mutex::new(std::collections::HashSet::new()));

    fn send_inputs_keys(keys: &[String], down: bool) -> Result<(), String> {
        let mut batch = Vec::with_capacity(keys.len());
        let mut tracked: Vec<((u16, bool), bool)> = Vec::with_capacity(keys.len());
        let ordered: Vec<&String> = if down {
            keys.iter().collect()
        } else {
            keys.iter().rev().collect()
        };
        for k in ordered {
            let (vk, ext) = win_vk_code(k).ok_or_else(|| format!("Windows 不支持此按键：{k}"))?;
            batch.push(key_input(vk, ext, down));
            tracked.push(((vk, ext), down));
        }
        if let Err((sent, msg)) = send_inputs_checked(&batch) {
            if down && sent > 0 {
                let to_release = keys_needing_release_after_partial_send(&tracked, sent);
                best_effort_release_keys(&to_release);
            }
            return Err(msg);
        }
        Ok(())
    }

    pub fn send_keys(keys: &[String], down: bool) -> Result<(), String> {
        let touches_alt = keys.iter().any(|k| matches!(k.as_str(), "alt" | "ralt"));
        if down {
            if let Some(res) = crate::winuhid::try_send_keys(keys, true) {
                if res.is_ok() {
                    if let Ok(mut held) = WINUHID_HELD_KEYS.lock() {
                        for k in keys {
                            held.insert(k.to_ascii_lowercase());
                        }
                    }
                    if touches_alt {
                        ALT_HELD.store(true, Ordering::SeqCst);
                        if let Ok(mut guard) = LAST_ALT_DOWN.lock() {
                            *guard = Some(Instant::now());
                        }
                    }
                    return Ok(());
                }
            }
            send_inputs_keys(keys, true)?;
        } else {
            let (uhid_keys, sendinput_keys): (Vec<String>, Vec<String>) = {
                let mut held = WINUHID_HELD_KEYS.lock().unwrap_or_else(|e| e.into_inner());
                let mut u = Vec::new();
                let mut s = Vec::new();
                for k in keys {
                    if held.remove(&k.to_ascii_lowercase()) {
                        u.push(k.clone());
                    } else {
                        s.push(k.clone());
                    }
                }
                (u, s)
            };
            let mut fallback_release = sendinput_keys;
            if !uhid_keys.is_empty() {
                let uhid_ok = crate::winuhid::try_send_keys(&uhid_keys, false)
                    .is_some_and(|r| r.is_ok());
                if !uhid_ok {
                    // WinUHid disconnected mid-hold; release via SendInput as best-effort fallback.
                    fallback_release.extend(uhid_keys);
                }
            }
            if !fallback_release.is_empty() {
                send_inputs_keys(&fallback_release, false)?;
            }
        }
        if touches_alt {
            ALT_HELD.store(down, Ordering::SeqCst);
            if down {
                if let Ok(mut guard) = LAST_ALT_DOWN.lock() {
                    *guard = Some(Instant::now());
                }
            }
        }
        Ok(())
    }

    pub fn tap_keys(keys: &[String]) -> Result<(), String> {
        if ALT_HELD.load(Ordering::SeqCst) {
            if let Ok(guard) = LAST_ALT_DOWN.lock() {
                if let Some(at) = *guard {
                    let elapsed = at.elapsed();
                    let min_gap = Duration::from_millis(70);
                    if elapsed < min_gap {
                        std::thread::sleep(min_gap - elapsed);
                    }
                }
            }
        }
        if let Some(res) = crate::winuhid::try_tap_keys(keys) {
            if res.is_ok() {
                return Ok(());
            }
        }
        let mut parsed = Vec::with_capacity(keys.len());
        for k in keys {
            parsed.push(win_vk_code(k).ok_or_else(|| format!("Windows 不支持此按键：{k}"))?);
        }
        if ALT_HELD.load(Ordering::SeqCst) {
            let downs: Vec<INPUT> = parsed
                .iter()
                .map(|&(vk, ext)| key_input(vk, ext, true))
                .collect();
            let tracked_downs: Vec<((u16, bool), bool)> =
                parsed.iter().map(|&k| (k, true)).collect();
            let ups: Vec<INPUT> = parsed
                .iter()
                .rev()
                .map(|&(vk, ext)| key_input(vk, ext, false))
                .collect();
            if let Err((sent, msg)) = send_inputs_checked(&downs) {
                if sent > 0 {
                    let to_release = keys_needing_release_after_partial_send(&tracked_downs, sent);
                    best_effort_release_keys(&to_release);
                }
                return Err(msg);
            }
            std::thread::sleep(Duration::from_millis(25));
            return send_inputs(&ups);
        }
        let mut batch = Vec::with_capacity(keys.len() * 2);
        let mut tracked: Vec<((u16, bool), bool)> = Vec::with_capacity(keys.len() * 2);
        for &(vk, ext) in &parsed {
            batch.push(key_input(vk, ext, true));
            tracked.push(((vk, ext), true));
        }
        for &(vk, ext) in parsed.iter().rev() {
            batch.push(key_input(vk, ext, false));
            tracked.push(((vk, ext), false));
        }
        if let Err((sent, msg)) = send_inputs_checked(&batch) {
            if sent > 0 {
                let to_release = keys_needing_release_after_partial_send(&tracked, sent);
                best_effort_release_keys(&to_release);
            }
            return Err(msg);
        }
        Ok(())
    }

    pub fn send_media(op: &str) -> Result<(), String> {
        let vk = win_media_vk(op).ok_or_else(|| format!("未知媒体操作：{op}"))?;
        let batch = [key_input(vk, true, true), key_input(vk, true, false)];
        send_inputs(&batch)
    }

    pub fn scroll(up: bool) -> Result<(), String> {
        let delta: i32 = if up { 360 } else { -360 };
        let input = INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx: 0,
                    dy: 0,
                    mouseData: delta as u32,
                    dwFlags: MOUSEEVENTF_WHEEL,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        send_inputs(&[input])
    }

    pub fn mouse_button(button: MouseAction, down: bool) -> Result<(), String> {
        let flag = match (button, down) {
            (MouseAction::Left | MouseAction::LeftDouble, true) => MOUSEEVENTF_LEFTDOWN,
            (MouseAction::Left | MouseAction::LeftDouble, false) => MOUSEEVENTF_LEFTUP,
            (MouseAction::Right, true) => MOUSEEVENTF_RIGHTDOWN,
            (MouseAction::Right, false) => MOUSEEVENTF_RIGHTUP,
            (MouseAction::Middle, true) => MOUSEEVENTF_MIDDLEDOWN,
            (MouseAction::Middle, false) => MOUSEEVENTF_MIDDLEUP,
        };
        let input = INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx: 0,
                    dy: 0,
                    mouseData: 0,
                    dwFlags: flag,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        send_inputs(&[input])
    }

    pub fn mouse_double_click() -> Result<(), String> {
        for _ in 0..2 {
            mouse_button(MouseAction::Left, true)?;
            mouse_button(MouseAction::Left, false)?;
        }
        Ok(())
    }

    pub fn move_mouse_delta(dx: i32, dy: i32) -> Result<(), String> {
        if dx == 0 && dy == 0 {
            return Ok(());
        }
        let input = INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx,
                    dy,
                    mouseData: 0,
                    dwFlags: MOUSEEVENTF_MOVE,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        send_inputs(&[input])
    }

    /// Put `text` on the clipboard as `CF_UNICODETEXT`.
    fn set_clipboard_text(text: &str) -> Result<(), String> {
        use windows_sys::Win32::Foundation::GlobalFree;
        use windows_sys::Win32::System::DataExchange::{
            CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
        };
        use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
        const CF_UNICODETEXT: u32 = 13;
        let wide: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
        unsafe {
            // Another program may hold the clipboard for a moment.
            let mut opened = false;
            for _ in 0..10 {
                if OpenClipboard(std::ptr::null_mut()) != 0 {
                    opened = true;
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            if !opened {
                return Err("剪贴板正被其他程序占用，请稍后再试".to_string());
            }
            let result = (|| {
                EmptyClipboard();
                let mem = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2);
                if mem.is_null() {
                    return Err("无法写入剪贴板".to_string());
                }
                let dst = GlobalLock(mem) as *mut u16;
                if dst.is_null() {
                    GlobalFree(mem);
                    return Err("无法写入剪贴板".to_string());
                }
                std::ptr::copy_nonoverlapping(wide.as_ptr(), dst, wide.len());
                GlobalUnlock(mem);
                // The clipboard owns the memory once accepted.
                if SetClipboardData(CF_UNICODETEXT, mem).is_null() {
                    GlobalFree(mem);
                    return Err("无法写入剪贴板".to_string());
                }
                Ok(())
            })();
            CloseClipboard();
            result
        }
    }

    pub fn type_text(text: &str, enter: bool) -> Result<(), String> {
        // Line breaks typed as characters do not become new lines in browsers and chat boxes:
        // multi-line text is pasted like v0.3.1 `input_text` (it stays on the clipboard).
        if text.contains(['\n', '\r']) {
            set_clipboard_text(text)?;
            tap_keys(&["ctrl".to_string(), "v".to_string()])?;
            if enter {
                tap_keys(&["enter".to_string()])?;
            }
            return Ok(());
        }
        let mut batch = Vec::with_capacity(text.len() * 2 + 2);
        for unit in text.encode_utf16() {
            batch.push(INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: 0,
                        wScan: unit,
                        dwFlags: KEYEVENTF_UNICODE,
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            });
            batch.push(INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: 0,
                        wScan: unit,
                        dwFlags: KEYEVENTF_UNICODE | KEYEVENTF_KEYUP,
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            });
        }
        send_inputs(&batch)?;
        if enter {
            tap_keys(&["enter".to_string()])?;
        }
        Ok(())
    }
}

pub fn win_send_keys(keys: &[String], down: bool) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        native::send_keys(keys, down)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (keys, down);
        Err("仅支持 Windows".to_string())
    }
}

pub fn win_tap_keys(keys: &[String]) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        native::tap_keys(keys)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = keys;
        Err("仅支持 Windows".to_string())
    }
}

pub fn win_send_media(op: &str) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        native::send_media(op)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = op;
        Err("仅支持 Windows".to_string())
    }
}

pub fn win_scroll(up: bool) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        native::scroll(up)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = up;
        Err("仅支持 Windows".to_string())
    }
}

pub fn win_mouse_button(button: MouseAction, down: bool) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        native::mouse_button(button, down)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (button, down);
        Err("仅支持 Windows".to_string())
    }
}

pub fn win_mouse_double_click() -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        native::mouse_double_click()
    }
    #[cfg(not(target_os = "windows"))]
    {
        Err("仅支持 Windows".to_string())
    }
}

pub fn win_move_mouse_delta(dx: i32, dy: i32) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        native::move_mouse_delta(dx, dy)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (dx, dy);
        Err("仅支持 Windows".to_string())
    }
}

pub fn win_type_text(text: &str, enter: bool) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        native::type_text(text, enter)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (text, enter);
        Err("仅支持 Windows".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_send_computes_unreleased_keys_in_reverse_order() {
        // send_keys([ctrl, shift, c], down=true) where only ctrl & shift got injected
        let down_batch = [("ctrl", true), ("shift", true), ("c", true)];
        assert_eq!(
            keys_needing_release_after_partial_send(&down_batch, 2),
            vec!["shift", "ctrl"]
        );
        assert!(keys_needing_release_after_partial_send(&down_batch, 0).is_empty());

        // tap_keys([ctrl, c]) batch where ctrl_down, c_down, c_up sent, but ctrl_up was dropped
        let tap_batch = [("ctrl", true), ("c", true), ("c", false), ("ctrl", false)];
        assert_eq!(
            keys_needing_release_after_partial_send(&tap_batch, 3),
            vec!["ctrl"]
        );
        // Full batch sent -> nothing left held
        assert!(keys_needing_release_after_partial_send(&tap_batch, 4).is_empty());
    }
}
