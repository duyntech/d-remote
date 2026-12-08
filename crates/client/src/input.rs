use d_remote_protocol::{MonitorInfo, MouseButtonKind, RemoteInputEvent};
use eframe::egui::Key;

#[cfg(windows)]
pub fn inject_input(event: &RemoteInputEvent, monitor: &MonitorInfo) {
    use std::mem::size_of;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        MapVirtualKeyW, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT,
        KEYBD_EVENT_FLAGS, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE,
        MAP_VIRTUAL_KEY_TYPE, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN,
        MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE,
        MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL,
        MOUSEINPUT, MOUSE_EVENT_FLAGS, VIRTUAL_KEY,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
        SM_YVIRTUALSCREEN,
    };

    fn map_to_virtual_desktop(x_norm: f32, y_norm: f32, monitor: &MonitorInfo) -> (i32, i32) {
        unsafe {
            let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
            let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
            let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1);
            let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1);

            let px = monitor.x as f64 + (x_norm.clamp(0.0, 1.0) as f64) * (monitor.width as f64 - 1.0).max(1.0);
            let py = monitor.y as f64 + (y_norm.clamp(0.0, 1.0) as f64) * (monitor.height as f64 - 1.0).max(1.0);

            let abs_x = (((px - vx as f64) * 65535.0) / (vw as f64 - 1.0).max(1.0)).round() as i32;
            let abs_y = (((py - vy as f64) * 65535.0) / (vh as f64 - 1.0).max(1.0)).round() as i32;
            (abs_x.clamp(0, 65535), abs_y.clamp(0, 65535))
        }
    }

    fn is_extended_vk(vk: u16) -> bool {
        matches!(
            vk,
            0x21..=0x28 // PageUp, PageDown, End, Home, Left, Up, Right, Down
            | 0x2D..=0x2E // Insert, Delete
            | 0x5B..=0x5D // LWin, RWin, Apps
            | 0xA3 // RCtrl
            | 0xA5 // RAlt
            | 0x6F // Numpad Divide
        )
    }

    unsafe {
        match *event {
            RemoteInputEvent::MouseMove { x_norm, y_norm } => {
                let (dx, dy) = map_to_virtual_desktop(x_norm, y_norm, monitor);
                let input = INPUT {
                    r#type: INPUT_MOUSE,
                    Anonymous: INPUT_0 {
                        mi: MOUSEINPUT {
                            dx,
                            dy,
                            mouseData: 0,
                            dwFlags: MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
                            time: 0,
                            dwExtraInfo: 0,
                        },
                    },
                };
                SendInput(&[input], size_of::<INPUT>() as i32);
            }
            RemoteInputEvent::MouseButton {
                button,
                pressed,
                x_norm,
                y_norm,
            } => {
                let (dx, dy) = map_to_virtual_desktop(x_norm, y_norm, monitor);
                let btn_flag: MOUSE_EVENT_FLAGS = match (button, pressed) {
                    (MouseButtonKind::Left, true) => MOUSEEVENTF_LEFTDOWN,
                    (MouseButtonKind::Left, false) => MOUSEEVENTF_LEFTUP,
                    (MouseButtonKind::Right, true) => MOUSEEVENTF_RIGHTDOWN,
                    (MouseButtonKind::Right, false) => MOUSEEVENTF_RIGHTUP,
                    (MouseButtonKind::Middle, true) => MOUSEEVENTF_MIDDLEDOWN,
                    (MouseButtonKind::Middle, false) => MOUSEEVENTF_MIDDLEUP,
                };
                let input = INPUT {
                    r#type: INPUT_MOUSE,
                    Anonymous: INPUT_0 {
                        mi: MOUSEINPUT {
                            dx,
                            dy,
                            mouseData: 0,
                            dwFlags: MOUSEEVENTF_MOVE
                                | MOUSEEVENTF_ABSOLUTE
                                | MOUSEEVENTF_VIRTUALDESK
                                | btn_flag,
                            time: 0,
                            dwExtraInfo: 0,
                        },
                    },
                };
                SendInput(&[input], size_of::<INPUT>() as i32);
            }
            RemoteInputEvent::MouseWheel { delta_x, delta_y } => {
                if delta_y != 0 {
                    let input = INPUT {
                        r#type: INPUT_MOUSE,
                        Anonymous: INPUT_0 {
                            mi: MOUSEINPUT {
                                dx: 0,
                                dy: 0,
                                mouseData: delta_y as u32,
                                dwFlags: MOUSEEVENTF_WHEEL,
                                time: 0,
                                dwExtraInfo: 0,
                            },
                        },
                    };
                    SendInput(&[input], size_of::<INPUT>() as i32);
                }
                if delta_x != 0 {
                    let input = INPUT {
                        r#type: INPUT_MOUSE,
                        Anonymous: INPUT_0 {
                            mi: MOUSEINPUT {
                                dx: 0,
                                dy: 0,
                                mouseData: delta_x as u32,
                                dwFlags: MOUSEEVENTF_HWHEEL,
                                time: 0,
                                dwExtraInfo: 0,
                            },
                        },
                    };
                    SendInput(&[input], size_of::<INPUT>() as i32);
                }
            }
            RemoteInputEvent::Key { vk_code, pressed } => {
                let scancode = MapVirtualKeyW(vk_code as u32, MAP_VIRTUAL_KEY_TYPE(0)) as u16;
                let mut flags: KEYBD_EVENT_FLAGS = if scancode != 0 {
                    KEYEVENTF_SCANCODE
                } else {
                    KEYBD_EVENT_FLAGS(0)
                };
                if is_extended_vk(vk_code) {
                    flags |= KEYEVENTF_EXTENDEDKEY;
                }
                if !pressed {
                    flags |= KEYEVENTF_KEYUP;
                }

                let input = INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wVk: if scancode != 0 {
                                VIRTUAL_KEY(0)
                            } else {
                                VIRTUAL_KEY(vk_code)
                            },
                            wScan: scancode,
                            dwFlags: flags,
                            time: 0,
                            dwExtraInfo: 0,
                        },
                    },
                };
                SendInput(&[input], size_of::<INPUT>() as i32);
            }
        }
    }
}

/// Map an `egui::Key` to a Windows Virtual-Key code (`VK_*`).
pub fn egui_key_to_vk(key: Key) -> Option<u16> {
    let vk = match key {
        Key::A => 0x41,
        Key::B => 0x42,
        Key::C => 0x43,
        Key::D => 0x44,
        Key::E => 0x45,
        Key::F => 0x46,
        Key::G => 0x47,
        Key::H => 0x48,
        Key::I => 0x49,
        Key::J => 0x4A,
        Key::K => 0x4B,
        Key::L => 0x4C,
        Key::M => 0x4D,
        Key::N => 0x4E,
        Key::O => 0x4F,
        Key::P => 0x50,
        Key::Q => 0x51,
        Key::R => 0x52,
        Key::S => 0x53,
        Key::T => 0x54,
        Key::U => 0x55,
        Key::V => 0x56,
        Key::W => 0x57,
        Key::X => 0x58,
        Key::Y => 0x59,
        Key::Z => 0x5A,
        Key::Num0 => 0x30,
        Key::Num1 => 0x31,
        Key::Num2 => 0x32,
        Key::Num3 => 0x33,
        Key::Num4 => 0x34,
        Key::Num5 => 0x35,
        Key::Num6 => 0x36,
        Key::Num7 => 0x37,
        Key::Num8 => 0x38,
        Key::Num9 => 0x39,
        Key::F1 => 0x70,
        Key::F2 => 0x71,
        Key::F3 => 0x72,
        Key::F4 => 0x73,
        Key::F5 => 0x74,
        Key::F6 => 0x75,
        Key::F7 => 0x76,
        Key::F8 => 0x77,
        Key::F9 => 0x78,
        Key::F10 => 0x79,
        Key::F11 => 0x7A,
        Key::F12 => 0x7B,
        Key::ArrowLeft => 0x25,
        Key::ArrowUp => 0x26,
        Key::ArrowRight => 0x27,
        Key::ArrowDown => 0x28,
        Key::Escape => 0x1B,
        Key::Tab => 0x09,
        Key::Backspace => 0x08,
        Key::Enter => 0x0D,
        Key::Space => 0x20,
        Key::Insert => 0x2D,
        Key::Delete => 0x2E,
        Key::Home => 0x24,
        Key::End => 0x23,
        Key::PageUp => 0x21,
        Key::PageDown => 0x22,
        Key::Minus => 0xBD,
        Key::Plus | Key::Equals => 0xBB,
        Key::Comma => 0xBC,
        Key::Period => 0xBE,
        Key::Slash => 0xBF,
        Key::Backslash => 0xDC,
        Key::Semicolon => 0xBA,
        Key::Quote => 0xDE,
        Key::Backtick => 0xC0,
        Key::OpenBracket => 0xDB,
        Key::CloseBracket => 0xDD,
        _ => return None,
    };
    Some(vk)
}

/// Lock or unlock physical keyboard and mouse input on the Host (requires elevated/service rights on Windows).
#[cfg(windows)]
pub fn set_host_input_blocked(locked: bool) -> bool {
    use windows::Win32::Foundation::BOOL;
    use windows::Win32::UI::Input::KeyboardAndMouse::BlockInput;
    unsafe { BlockInput(BOOL(if locked { 1 } else { 0 })).is_ok() }
}

/// Trigger Windows Secure Attention Sequence (Ctrl+Alt+Del) via `sas.dll!SendSAS`.
/// Works when running as a Windows SYSTEM Service (Phase 2).
#[cfg(windows)]
pub fn trigger_ctrl_alt_del() -> bool {
    use windows::core::{s, w};
    use windows::Win32::Foundation::{FreeLibrary, BOOL};
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

    unsafe {
        let Ok(module) = LoadLibraryW(w!("sas.dll")) else {
            return false;
        };
        let proc = GetProcAddress(module, s!("SendSAS"));
        let ok = if let Some(func) = proc {
            let send_sas: extern "system" fn(BOOL) = std::mem::transmute(func);
            send_sas(BOOL(0)); // FALSE = called from service
            true
        } else {
            false
        };
        let _ = FreeLibrary(module);
        ok
    }
}
