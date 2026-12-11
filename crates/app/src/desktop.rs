//! Desktop integration: one running instance, the tray icon and the taskbar.

use std::{
    io::{Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    thread,
    time::Duration,
};

/// What the tray or a second launch asks the running app to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    Show,
    // Only the tray sends these, and there is no tray off Windows yet.
    #[cfg_attr(not(windows), allow(dead_code))]
    Toggle,
    #[cfg_attr(not(windows), allow(dead_code))]
    Next,
    #[cfg_attr(not(windows), allow(dead_code))]
    Previous,
    #[cfg_attr(not(windows), allow(dead_code))]
    Quit,
}

/// Loopback port that marks the running instance.
const PORT: u16 = 47_632;
const HELLO: &[u8] = b"oxitune show\n";
const REPLY: &[u8] = b"oxitune ok\n";

/// `None`: Oxitune already runs and has been asked to show itself. The
/// listener is missing when some other program holds the port; the app then
/// starts without the single-instance guard. After an update (`restarted`) the
/// outgoing instance is given a few seconds to let go first.
pub fn claim(restarted: bool) -> Option<Option<TcpListener>> {
    for _ in 0..if restarted { 50 } else { 0 } {
        if let Ok(listener) = TcpListener::bind((Ipv4Addr::LOCALHOST, PORT)) {
            return Some(Some(listener));
        }
        thread::sleep(Duration::from_millis(100));
    }
    match TcpListener::bind((Ipv4Addr::LOCALHOST, PORT)) {
        Ok(listener) => Some(Some(listener)),
        Err(_) if ask_to_show(PORT) => None,
        Err(_) => Some(None),
    }
}

fn ask_to_show(port: u16) -> bool {
    // This process was just started by the user, so it may hand its right to
    // take the foreground to the running one.
    #[cfg(windows)]
    let _ = winsafe::AllowSetForegroundWindow(None);

    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let wait = Duration::from_secs(2);
    let Ok(mut stream) = TcpStream::connect_timeout(&address, wait) else {
        return false;
    };
    let mut reply = [0; REPLY.len()];
    stream.set_read_timeout(Some(wait)).is_ok()
        && stream.write_all(HELLO).is_ok()
        && stream.read_exact(&mut reply).is_ok()
        && reply == REPLY
}

/// Answer later launches, calling `on_show` for each.
pub fn serve(listener: TcpListener, on_show: impl Fn() + Send + 'static) {
    thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut hello = [0; HELLO.len()];
            // A silent client must not block the next one.
            if stream
                .set_read_timeout(Some(Duration::from_secs(1)))
                .is_ok()
                && stream.read_exact(&mut hello).is_ok()
                && hello == HELLO
            {
                on_show();
                let _ = stream.write_all(REPLY);
            }
        }
    });
}

#[cfg(windows)]
pub use windows::{Tray, set_taskbar_button};

#[cfg(windows)]
mod windows {
    use oxitune_core::Lang;
    use tray_icon::{
        Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
        menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
    };
    use winsafe::{self as w, co, prelude::*};

    use super::Signal;
    use crate::i18n::tr;

    /// Lives as long as the icon should be shown.
    pub struct Tray {
        _icon: TrayIcon,
    }

    impl Tray {
        /// `send` is called from the UI thread's message loop.
        pub fn new(
            lang: Lang,
            send: impl Fn(Signal) + Send + Sync + Clone + 'static,
        ) -> Option<Tray> {
            let item = |id: &str, en, vi| MenuItem::with_id(id, tr(lang, en, vi), true, None);
            let menu = Menu::new();
            menu.append_items(&[
                &item("show", "Open Oxitune", "Mở Oxitune"),
                &PredefinedMenuItem::separator(),
                &item("toggle", "Play / pause", "Phát / tạm dừng"),
                &item("next", "Next", "Bài sau"),
                &item("previous", "Previous", "Bài trước"),
                &PredefinedMenuItem::separator(),
                &item("quit", "Quit", "Thoát"),
            ])
            .ok()?;

            let from_menu = send.clone();
            MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
                from_menu(match event.id.0.as_str() {
                    "toggle" => Signal::Toggle,
                    "next" => Signal::Next,
                    "previous" => Signal::Previous,
                    "quit" => Signal::Quit,
                    _ => Signal::Show,
                });
            }));
            TrayIconEvent::set_event_handler(Some(move |event| {
                if let TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } = event
                {
                    send(Signal::Show);
                }
            }));

            let icon = TrayIconBuilder::new()
                .with_tooltip("Oxitune")
                .with_icon(icon()?)
                .with_menu(Box::new(menu))
                .with_menu_on_left_click(false)
                .build()
                .ok()?;
            Some(Tray { _icon: icon })
        }
    }

    fn icon() -> Option<Icon> {
        Icon::from_rgba(crate::theme::mark_rgba(32)?, 32, 32).ok()
    }

    /// Add or remove the taskbar button of the window titled `title`. Hiding the
    /// window instead would stop eframe's update loop, and with it playback.
    pub fn set_taskbar_button(title: &str, shown: bool) -> bool {
        let Ok(Some(window)) = w::HWND::FindWindow(None, Some(title)) else {
            return false;
        };
        let _com = w::CoInitializeEx(co::COINIT::APARTMENTTHREADED);
        let Ok(taskbar) = w::CoCreateInstance::<w::ITaskbarList>(
            &co::CLSID::TaskbarList,
            None::<&w::IUnknown>,
            co::CLSCTX::INPROC_SERVER,
        ) else {
            return false;
        };
        if taskbar.HrInit().is_err() {
            return false;
        }
        if shown {
            let added = taskbar.AddTab(&window).is_ok();
            window.SetForegroundWindow();
            added
        } else {
            taskbar.DeleteTab(&window).is_ok()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_launch_wakes_the_first() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let (sender, receiver) = std::sync::mpsc::channel();
        serve(listener, move || sender.send(()).unwrap());
        assert!(ask_to_show(port));
        assert!(receiver.recv_timeout(Duration::from_secs(2)).is_ok());
    }

    #[test]
    fn a_stranger_on_the_port_is_not_mistaken_for_us() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let _ = stream.write_all(b"HTTP/1.1 400 Bad Request\r\n");
            }
        });
        assert!(!ask_to_show(port));
    }
}
