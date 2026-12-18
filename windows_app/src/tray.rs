#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayAction {
    ToggleWindow,
    Refresh,
    OpenSettings,
    Quit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayVisualState {
    Idle,
    Ok,
    Low,
    Critical,
}

pub fn render_bt_rgba(state: TrayVisualState) -> Vec<u8> {
    const S: usize = 32;
    let mut px = vec![0u8; S * S * 4];
    let (r, g, b, a): (u8, u8, u8, u8) = match state {
        TrayVisualState::Idle => (140, 145, 155, 220),
        TrayVisualState::Ok => (92, 168, 244, 255),
        TrayVisualState::Low => (238, 160, 64, 255),
        TrayVisualState::Critical => (235, 82, 76, 255),
    };
    let set = |px: &mut [u8], x: usize, y: usize, col: (u8, u8, u8, u8)| {
        if x < S && y < S {
            let i = (y * S + x) * 4;
            px[i] = col.0;
            px[i + 1] = col.1;
            px[i + 2] = col.2;
            px[i + 3] = col.3;
        }
    };
    // Circular badge background
    for y in 2..30 {
        for x in 2..30 {
            let dx = x as f32 - 15.5;
            let dy = y as f32 - 15.5;
            let dist = (dx * dx + dy * dy).sqrt();
            if dist <= 13.5 && dist >= 11.5 {
                set(&mut px, x, y, (r, g, b, a));
            } else if dist < 11.5 {
                set(&mut px, x, y, (24, 26, 32, 240));
            }
        }
    }
    // Bluetooth rune stem
    for y in 7..25 {
        set(&mut px, 15, y, (r, g, b, 255));
        set(&mut px, 16, y, (r, g, b, 255));
    }
    // Diagonals
    for i in 0..6usize {
        set(&mut px, 16 + i, 7 + i, (r, g, b, 255));
        set(&mut px, 16 + i, 8 + i, (r, g, b, 255));
        set(&mut px, 21 - i, 12 + i, (r, g, b, 255));
        set(&mut px, 21 - i, 13 + i, (r, g, b, 255));
        set(&mut px, 16 + i, 15 + i, (r, g, b, 255));
        set(&mut px, 16 + i, 16 + i, (r, g, b, 255));
        set(&mut px, 21 - i, 20 + i, (r, g, b, 255));
        set(&mut px, 21 - i, 19 + i, (r, g, b, 255));
    }
    for i in 0..5usize {
        set(&mut px, 15 - i, 15 - i, (r, g, b, 255));
        set(&mut px, 15 - i, 16 - i, (r, g, b, 255));
        set(&mut px, 15 - i, 16 + i, (r, g, b, 255));
        set(&mut px, 15 - i, 15 + i, (r, g, b, 255));
    }
    px
}

#[cfg(not(windows))]
pub struct AppTray;

#[cfg(not(windows))]
impl AppTray {
    pub fn new() -> Option<Self> {
        None
    }
    pub fn update(&mut self, _state: TrayVisualState, _tooltip: &str) {}
    pub fn refresh_labels(&mut self) {}
    pub fn poll_actions(&self) -> Vec<TrayAction> {
        Vec::new()
    }
}

#[cfg(windows)]
mod imp {
    use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
    use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

    use crate::i18n::{tr, trf};

    use super::{render_bt_rgba, TrayAction, TrayVisualState};

    pub struct AppTray {
        tray: TrayIcon,
        item_open: MenuItem,
        item_refresh: MenuItem,
        item_settings: MenuItem,
        item_quit: MenuItem,
        last_state: TrayVisualState,
        last_tooltip: String,
    }

    impl AppTray {
        pub fn new() -> Option<Self> {
            let menu = Menu::new();
            let item_open = MenuItem::with_id(
                MenuId::new("open"),
                trf("Open {0}", &["Maprisma Bluetooth Monitor"]),
                true,
                None,
            );
            let item_refresh = MenuItem::with_id(MenuId::new("refresh"), "Refresh", true, None);
            let item_settings =
                MenuItem::with_id(MenuId::new("settings"), "Bluetooth Settings", true, None);
            let item_quit = MenuItem::with_id(MenuId::new("quit"), tr("Quit tray"), true, None);
            let _ = menu.append(&item_open);
            let _ = menu.append(&PredefinedMenuItem::separator());
            let _ = menu.append(&item_refresh);
            let _ = menu.append(&item_settings);
            let _ = menu.append(&PredefinedMenuItem::separator());
            let _ = menu.append(&item_quit);

            let icon = Icon::from_rgba(render_bt_rgba(TrayVisualState::Idle), 32, 32).ok()?;
            let tooltip = tr("No devices connected");
            let tray = TrayIconBuilder::new()
                .with_menu(Box::new(menu))
                .with_tooltip(&tooltip)
                .with_icon(icon)
                .build()
                .ok()?;

            Some(Self {
                tray,
                item_open,
                item_refresh,
                item_settings,
                item_quit,
                last_state: TrayVisualState::Idle,
                last_tooltip: tooltip,
            })
        }

        pub fn update(&mut self, state: TrayVisualState, tooltip: &str) {
            if state != self.last_state {
                if let Ok(icon) = Icon::from_rgba(render_bt_rgba(state), 32, 32) {
                    let _ = self.tray.set_icon(Some(icon));
                    self.last_state = state;
                }
            }
            if tooltip != self.last_tooltip {
                let _ = self.tray.set_tooltip(Some(tooltip));
                self.last_tooltip = tooltip.to_string();
            }
        }

        pub fn refresh_labels(&mut self) {
            self.item_open
                .set_text(trf("Open {0}", &["Maprisma Bluetooth Monitor"]));
            let _ = &self.item_refresh;
            let _ = &self.item_settings;
            self.item_quit.set_text(tr("Quit tray"));
        }

        pub fn poll_actions(&self) -> Vec<TrayAction> {
            let mut actions = Vec::new();
            while let Ok(ev) = TrayIconEvent::receiver().try_recv() {
                if let TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } = ev
                {
                    actions.push(TrayAction::ToggleWindow);
                }
            }
            while let Ok(ev) = MenuEvent::receiver().try_recv() {
                match ev.id.0.as_str() {
                    "open" => actions.push(TrayAction::ToggleWindow),
                    "refresh" => actions.push(TrayAction::Refresh),
                    "settings" => actions.push(TrayAction::OpenSettings),
                    "quit" => actions.push(TrayAction::Quit),
                    _ => {}
                }
            }
            actions
        }
    }
}

#[cfg(windows)]
pub use imp::AppTray;
