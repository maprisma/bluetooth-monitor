#[path = "../i18n.rs"]
mod i18n;
use i18n::tr;
mod model;
#[path = "../shared.rs"]
mod shared;
use model::Action;
use shared::*;
use maprisma_kit_tray::{Event, Look, MenuItem, Tray, watch::FileStamp, window::AppWindow};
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
        .children(item.children.iter().map(menu_of).collect())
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
                let action = match event {
                    Event::Activate { .. } => Some(Action::Activate),
                    Event::SecondaryActivate { .. } => Some(Action::Open),
                    Event::Menu(id) => model::menu().activate(id),
                    Event::Scroll { .. } => None,
                };
                match action {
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
        assert_eq!(shown.children.len(), ours.children.len());
        assert_eq!(shown.find(1).unwrap().label, ours.find(1).unwrap().label);
        assert_eq!(shown.find(10).unwrap().label, ours.find(10).unwrap().label);
        // Clicks map back to the app's actions.
        assert_eq!(ours.activate(1), Some(Action::Open));
        assert_eq!(ours.activate(2), Some(Action::Quit));
        assert_eq!(ours.activate(10), Some(Action::Language(0)));
        assert_eq!(ours.activate(99), None);
    }
    #[test]
    fn the_look_starts_with_the_hollow_icon() {
        let l = look("x".into(), ICON_OFF);
        assert_eq!((l.icon_name.as_str(), l.tooltip_icon.as_str(), l.tooltip_body.as_str()), (ICON_OFF, ICON, "x"));
    }
}
