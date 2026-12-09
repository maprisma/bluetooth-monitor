#[path = "../i18n.rs"]
mod i18n;
use i18n::tr;
mod model;
#[path = "../shared.rs"]
mod shared;
use model::Action;
use shared::*;
use maprisma_kit_tray::{Event, Kind, Look, MenuItem, Tray, watch::FileStamp, window::AppWindow};
use std::time::Duration;
use tokio::sync::mpsc;

pub const ICON: &str = "io.github.ubruckhaus.CosmicMaprismaBluetoothMonitor-symbolic";
/// No device connected (data/icons/bluetooth-monitor-off-symbolic.svg, installed under this name).
/// A device is connected: the normal icon in the theme accent
/// (data/icons/bluetooth-monitor-active-symbolic.svg, installed under this name).
pub const ICON_ACTIVE: &str = "io.github.ubruckhaus.CosmicMaprismaBluetoothMonitor-active-symbolic";
pub const ICON_OFF: &str = "io.github.ubruckhaus.CosmicMaprismaBluetoothMonitor-off-symbolic";

const BUS_NAME: &str = "io.github.ubruckhaus.CosmicMaprismaBluetoothMonitor.Tray";

/// The app's menu (with its actions) as the shared tray shows it.
fn menu_of(item: &model::Item) -> MenuItem {
    MenuItem::item(item.id, item.label.clone())
        .enabled(item.enabled)
        .kind(if item.separator { Kind::Separator } else { Kind::Normal })
        .children(item.children.iter().map(menu_of).collect())
}

/// What a tray event does: left click toggles the window, middle click opens it, the menu
/// runs its entry's action.
fn action_of(event: Event) -> Option<Action> {
    match event {
        Event::Activate { .. } => Some(Action::Activate),
        Event::SecondaryActivate { .. } => Some(Action::Open),
        Event::Menu(id) => model::menu().activate(id),
        _ => None, // scroll, menu opened/closed: nothing (as before)
    }
}

fn look(tooltip: String, icon: &str) -> Look {
    Look {
        id: "maprisma-bluetooth-monitor".into(),
        title: tr("Maprisma Bluetooth Monitor").into(),
        icon_name: icon.into(),
        attention_icon_name: ICON.into(),
        tooltip_icon: ICON.into(),
        tooltip_title: tr("Maprisma Bluetooth Monitor").into(),
        tooltip_body: tooltip,
        menu: menu_of(&model::menu()),
        ..Default::default()
    }
}

/// Menu, title and tooltip again (after a language change).
async fn relabel(tray: &Tray, latest: &serde_json::Value, settings: &serde_json::Value) -> zbus::Result<()> {
    let (menu, title, tooltip) = (menu_of(&model::menu()), tr("Maprisma Bluetooth Monitor").to_string(), model::tooltip(latest, settings));
    tray.update(|l| {
        l.menu = menu;
        l.title = title.clone();
        l.tooltip_title = title;
        l.tooltip_body = tooltip;
    })
    .await
}

async fn snapshots(tx: mpsc::UnboundedSender<serde_json::Value>) {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    loop {
        if let Some(script) = script_path("bluetooth-monitor.py") {
            if let Ok(mut child) = tokio::process::Command::new("python3")
                .arg("-I")
                .arg(script)
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::null())
                .kill_on_drop(true)
                .spawn()
            {
                let mut input = child.stdin.take().unwrap();
                let settings = model::settings();
                let _ = input.write_all(format!("{}\n", serde_json::json!({"cmd":"options", "other_devices":settings.get("other_devices").and_then(serde_json::Value::as_bool).unwrap_or(true)})).as_bytes()).await;
                let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    if let Ok(snapshot) = serde_json::from_str(&line) {
                        if tx
                            .send(snapshot)
                            .is_err()
                        {
                            return;
                        }
                    }
                }
                let _ = child.kill().await;
                let _ = child.wait().await;
            }
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}
#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    i18n::set_language(model::settings()["language"].as_str().unwrap_or("auto"));
    // One tray per session: a second one ends here.
    let Some((tray, mut events)) = maprisma_kit_tray::start(BUS_NAME, look(tr("Looking for devices …").into(), ICON_OFF)).await? else {
        return Ok(());
    };
    let window = AppWindow::sibling(WINDOW_BUS, "/Window", "io.github.ubruckhaus.BluetoothMonitor.Window", "maprisma-bluetooth-monitor", &["--window"]);
    let (status_tx, mut status_rx) = mpsc::unbounded_channel();
    let helper = tokio::spawn(snapshots(status_tx));
    let mut latest = serde_json::Value::Null;
    // The settings file (language, hidden devices) is read again only after it changed:
    // a stat every second instead of a read and parse.
    let mut settings = model::settings();
    let mut stamp = FileStamp::new(model::settings_path().unwrap_or_default());
    let mut language_tick = tokio::time::interval(Duration::from_secs(1));
    language_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut language = settings["language"].as_str().unwrap_or("auto").to_string();
    loop {
        tokio::select! {
            _ = language_tick.tick() => {
                if !stamp.changed() {
                    continue;
                }
                settings = model::settings();
                let current = settings["language"].as_str().unwrap_or("auto").to_string();
                if current != language {
                    language = current;
                    i18n::set_language(&language);
                    relabel(&tray, &latest, &settings).await?;
                }
            }
            Some(snapshot) = status_rx.recv() => {
                latest = snapshot;
                let (text, icon) = (model::tooltip(&latest, &settings), model::icon_for(&latest, &settings));
                tray.update(|l| {
                    l.tooltip_body = text;
                    l.icon_name = icon.into();
                })
                .await?;
            }
            Some(event) = events.recv() => {
                match action_of(event) {
                    Some(Action::Language(index)) => {
                        let code = i18n::language_choices()[index].0.clone();
                        model::save_language(&code);
                        i18n::set_language(&code);
                        settings = model::settings();
                        language = code;
                        stamp.changed(); // our own write: already applied
                        relabel(&tray, &latest, &settings).await?;
                    }
                    Some(Action::Quit) => {
                        helper.abort();
                        let _ = helper.await;
                        return Ok(());
                    }
                    Some(Action::Open) => window.open(tray.connection()).await,
                    Some(Action::Activate) => window.toggle(tray.connection()).await,
                    None => {}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_shared_menu_mirrors_the_apps() {
        let ours = model::menu();
        let shown = menu_of(&ours);
        fn same(a: &MenuItem, b: &model::Item) {
            assert_eq!((a.id, &a.label, a.enabled), (b.id, &b.label, b.enabled));
            assert_eq!(a.kind == Kind::Separator, b.separator);
            assert_eq!(a.children.len(), b.children.len());
            a.children.iter().zip(&b.children).for_each(|(a, b)| same(a, b));
        }
        same(&shown, &ours);
        for id in [1, 2, 3, 10] {
            assert!(shown.find(id).unwrap().enabled);
        }
        assert_eq!(shown.find(2).unwrap().label, tr("Quit tray"));
        assert_eq!(shown.find(3).unwrap().children.len(), i18n::language_choices().len());
        // Clicks map back to the app's actions.
        assert_eq!(action_of(Event::Menu(1)), Some(Action::Open));
        assert_eq!(action_of(Event::Menu(2)), Some(Action::Quit));
        assert_eq!(action_of(Event::Menu(10)), Some(Action::Language(0)));
        assert_eq!(action_of(Event::Menu(3)), None);
        assert_eq!(action_of(Event::Menu(99)), None);
        assert_eq!(action_of(Event::Activate { x: 0, y: 0 }), Some(Action::Activate));
        assert_eq!(action_of(Event::SecondaryActivate { x: 0, y: 0 }), Some(Action::Open));
        assert_eq!(action_of(Event::Scroll { delta: 1, orientation: "vertical".into() }), None);
        assert_eq!(action_of(Event::MenuOpened(0)), None);
        assert_eq!(action_of(Event::MenuClosed(0)), None);
    }
    #[test]
    fn the_look_starts_with_the_hollow_icon() {
        let l = look("x".into(), ICON_OFF);
        assert_eq!(
            (l.id.as_str(), l.icon_name.as_str(), l.attention_icon_name.as_str(), l.tooltip_icon.as_str(), l.tooltip_body.as_str()),
            ("maprisma-bluetooth-monitor", ICON_OFF, ICON, ICON, "x")
        );
        assert_eq!((l.title.clone(), l.tooltip_title.clone()), (tr("Maprisma Bluetooth Monitor").to_string(), tr("Maprisma Bluetooth Monitor").to_string()));
        assert_eq!(l.status, maprisma_kit_tray::Status::Active);
    }
}
