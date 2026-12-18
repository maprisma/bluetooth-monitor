use std::collections::HashMap;
use std::process::Command;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde::Deserialize;

use crate::model::{
    format_mac, infer_device_kind, AdapterInfo, Config, DeviceInfo, ReceiverInfo, Snapshot,
};

pub enum CollectorCmd {
    UpdateConfig(Config),
    SetWindowVisible(bool),
    RefreshNow,
}

pub struct CollectorHandle {
    pub tx: Sender<CollectorCmd>,
}

pub fn spawn_collector(
    initial_config: Config,
    shared: Arc<Mutex<Option<Snapshot>>>,
    on_update: Box<dyn Fn() + Send + 'static>,
) -> CollectorHandle {
    let (tx, rx) = mpsc::channel();
    thread::Builder::new()
        .name("bt-collector".to_string())
        .spawn(move || {
            let mut config = initial_config;
            let mut visible = true;
            loop {
                let snap = collect_snapshot();
                if let Ok(mut guard) = shared.lock() {
                    *guard = Some(snap);
                }
                on_update();

                let secs = if visible {
                    config.refresh_interval.min(8)
                } else {
                    config.refresh_interval
                };
                let deadline = Instant::now() + Duration::from_secs(secs.max(2));
                loop {
                    let now = Instant::now();
                    if now >= deadline {
                        break;
                    }
                    match rx.recv_timeout(deadline - now) {
                        Ok(CollectorCmd::UpdateConfig(cfg)) => config = cfg,
                        Ok(CollectorCmd::SetWindowVisible(v)) => {
                            let woke = !visible && v;
                            visible = v;
                            if woke {
                                break;
                            }
                        }
                        Ok(CollectorCmd::RefreshNow) => break,
                        Err(mpsc::RecvTimeoutError::Timeout) => break,
                        Err(mpsc::RecvTimeoutError::Disconnected) => return,
                    }
                }
            }
        })
        .expect("failed to spawn bt collector");
    CollectorHandle { tx }
}

fn new_hidden_command(program: &str) -> Command {
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let _ = &mut cmd;
    cmd
}

pub fn open_bluetooth_settings() {
    #[cfg(windows)]
    {
        let _ = new_hidden_command("cmd")
            .args(["/C", "start", "", "ms-settings:bluetooth"])
            .spawn();
    }
}

#[derive(Deserialize)]
struct RawPayload {
    #[serde(default)]
    adapters: Vec<RawAdapter>,
    #[serde(default)]
    receivers: Vec<RawReceiver>,
    #[serde(default)]
    devices: Vec<RawDevice>,
}

#[derive(Deserialize)]
struct RawAdapter {
    #[serde(default)]
    name: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    manufacturer: String,
}

#[derive(Deserialize)]
struct RawReceiver {
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: String,
}

#[derive(Deserialize)]
struct RawDevice {
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    connected: bool,
    battery: Option<i64>,
    address: Option<String>,
    #[serde(default)]
    manufacturer: String,
    #[serde(default)]
    class_name: String,
}

const PS_SCRIPT: &str = r#"
$ErrorActionPreference = 'SilentlyContinue'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8

$btKey = '{104EA319-6EE2-4701-BD47-8DDBF425BBE5} 2'
$connKey = '{83DA6326-97A6-4088-9453-A1923F573B29} 15'
$addrKey = '{2BD67D8B-8BEB-48D5-87E0-6CDA3428040A} 1'

$adapters = @()
$receivers = @()
$devices = @()

$allBt = Get-PnpDevice -Class Bluetooth
foreach ($d in $allBt) {
    if ($d.InstanceId -like 'USB\*' -or $d.InstanceId -like 'PCI\*' -or $d.InstanceId -like 'ACPI\*') {
        $adapters += [PSCustomObject]@{
            name = [string]$d.FriendlyName
            status = [string]$d.Status
            manufacturer = [string]$d.Manufacturer
        }
        continue
    }
    if (-not $d.FriendlyName) { continue }
    $fn = [string]$d.FriendlyName
    if ($fn -match 'Enumerator|Protocol|Transport|RFCOMM|Service|AVRCP|A2DP|Device Information|Generic Access|Generic Attribute|GATT') { continue }

    $batProp = Get-PnpDeviceProperty -InstanceId $d.InstanceId -KeyName $btKey
    $connProp = Get-PnpDeviceProperty -InstanceId $d.InstanceId -KeyName $connKey
    $addrProp = Get-PnpDeviceProperty -InstanceId $d.InstanceId -KeyName $addrKey

    $bat = $null
    if ($batProp -and $null -ne $batProp.Data) { $bat = [int]$batProp.Data }
    $conn = $false
    if ($connProp -and $connProp.Data -eq $true) { $conn = $true }
    elseif ($d.Status -eq 'OK' -and $null -ne $bat) { $conn = $true }
    $addr = $null
    if ($addrProp -and $addrProp.Data) { $addr = [string]$addrProp.Data }
    elseif ($d.InstanceId -match 'DEV_([0-9A-Fa-f]{12})') { $addr = $Matches[1] }

    $devices += [PSCustomObject]@{
        id = [string]$d.InstanceId
        name = $fn
        connected = $conn
        battery = $bat
        address = $addr
        manufacturer = [string]$d.Manufacturer
        class_name = 'Bluetooth'
    }
}

$logi = Get-PnpDevice -Class USB,HIDClass -Status OK | Where-Object { $_.InstanceId -match 'VID_046D&PID_(C52B|C532|C548|C539|C53F|C541|C545|C547|C52F|C534|C53E)' }
foreach ($r in $logi) {
    $receivers += [PSCustomObject]@{
        id = [string]$r.InstanceId
        name = if ($r.FriendlyName) { [string]$r.FriendlyName } else { 'Logitech Receiver' }
    }
}

$out = [PSCustomObject]@{
    adapters = @($adapters)
    receivers = @($receivers)
    devices = @($devices)
}
$out | ConvertTo-Json -Depth 4 -Compress
"#;

pub fn collect_snapshot() -> Snapshot {
    #[cfg(not(windows))]
    {
        Snapshot::default()
    }

    #[cfg(windows)]
    {
        let output = new_hidden_command("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", PS_SCRIPT])
            .output();
        let Ok(out) = output else {
            return Snapshot {
                error: Some("powershell.exe could not be started".to_string()),
                ..Default::default()
            };
        };
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Snapshot {
                error: Some(if err.is_empty() {
                    format!("collector exited with {}", out.status)
                } else {
                    err
                }),
                ..Default::default()
            };
        }
        let stdout = String::from_utf8_lossy(&out.stdout);
        parse_payload(stdout.trim())
    }
}

fn classify_receiver_kind(id: &str) -> &'static str {
    let u = id.to_ascii_uppercase();
    if u.contains("PID_C548") {
        "Logitech Bolt"
    } else if u.contains("PID_C52B") || u.contains("PID_C532") {
        "Logitech Unifying"
    } else if u.contains("PID_C539")
        || u.contains("PID_C53F")
        || u.contains("PID_C541")
        || u.contains("PID_C545")
        || u.contains("PID_C547")
    {
        "Logitech Lightspeed"
    } else if u.contains("PID_C52F") || u.contains("PID_C534") || u.contains("PID_C53E") {
        "Logitech Nano"
    } else {
        "USB Dongle"
    }
}

pub fn parse_payload(json_str: &str) -> Snapshot {
    if json_str.is_empty() {
        return Snapshot::default();
    }
    let parsed: RawPayload = match serde_json::from_str(json_str) {
        Ok(p) => p,
        Err(e) => {
            return Snapshot {
                error: Some(format!("parse error: {e}")),
                ..Default::default()
            }
        }
    };

    let adapters = parsed
        .adapters
        .into_iter()
        .filter(|a| !a.name.trim().is_empty())
        .map(|a| AdapterInfo {
            name: a.name.trim().to_string(),
            status: a.status.trim().to_string(),
            manufacturer: a.manufacturer.trim().to_string(),
        })
        .collect();

    let mut seen_recv = HashMap::new();
    for r in parsed.receivers {
        let kind = classify_receiver_kind(&r.id).to_string();
        let key = format!("{kind}:{}", r.name.trim());
        seen_recv.entry(key).or_insert(ReceiverInfo {
            id: r.id,
            name: r.name.trim().to_string(),
            kind,
        });
    }
    let receivers: Vec<ReceiverInfo> = seen_recv.into_values().collect();

    // Deduplicate Bluetooth devices by normalized MAC address (or lowercased name),
    // merging battery level and connected state across HFP/A2DP/LE PnP entries.
    let mut by_key: HashMap<String, DeviceInfo> = HashMap::new();
    for d in parsed.devices {
        let name = d.name.trim().to_string();
        if name.is_empty() {
            continue;
        }
        let mac = d.address.as_deref().and_then(format_mac);
        let key = mac
            .clone()
            .unwrap_or_else(|| name.to_ascii_lowercase());
        let bat = d.battery.and_then(|b| (0..=100).contains(&b).then_some(b as u8));
        let kind = infer_device_kind(&name).to_string();
        let transport = if d.class_name.is_empty() {
            "Bluetooth".to_string()
        } else {
            d.class_name
        };

        by_key
            .entry(key.clone())
            .and_modify(|existing| {
                existing.connected |= d.connected;
                if existing.battery.is_none() {
                    existing.battery = bat;
                }
                if existing.address.is_none() {
                    existing.address = mac.clone();
                }
                if existing.kind == "other" && kind != "other" {
                    existing.kind = kind.clone();
                }
                if name.len() < existing.name.len() && !name.is_empty() {
                    existing.name = name.clone();
                }
            })
            .or_insert(DeviceInfo {
                id: key,
                name,
                kind,
                transport,
                connected: d.connected,
                battery: bat,
                address: mac,
                manufacturer: d.manufacturer.trim().to_string(),
            });
    }

    let mut devices: Vec<DeviceInfo> = by_key.into_values().collect();
    devices.sort_by(|a, b| {
        b.connected
            .cmp(&a.connected)
            .then_with(|| match (a.battery, b.battery) {
                (Some(x), Some(y)) => x.cmp(&y),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => std::cmp::Ordering::Equal,
            })
            .then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()))
    });

    Snapshot {
        adapters,
        receivers,
        devices,
        error: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merges_duplicate_bt_entries_and_sorts_by_battery() {
        let json = r#"{
            "adapters": [{"name": "Intel Wireless Bluetooth", "status": "OK", "manufacturer": "Intel"}],
            "receivers": [{"id": "USB\\VID_046D&PID_C548\\1", "name": "Logi Bolt Receiver"}],
            "devices": [
                {"id": "1", "name": "MX Master 3S", "connected": true, "battery": 85, "address": "112233445566"},
                {"id": "2", "name": "AirPods Pro Stereo", "connected": true, "battery": null, "address": "aabbccddeeff"},
                {"id": "3", "name": "AirPods Pro", "connected": true, "battery": 15, "address": "AA:BB:CC:DD:EE:FF"}
            ]
        }"#;
        let snap = parse_payload(json);
        assert_eq!(snap.adapters.len(), 1);
        assert_eq!(snap.receivers.len(), 1);
        assert_eq!(snap.receivers[0].kind, "Logitech Bolt");
        assert_eq!(snap.devices.len(), 2);
        assert_eq!(snap.devices[0].name, "AirPods Pro");
        assert_eq!(snap.devices[0].battery, Some(15));
        assert_eq!(snap.devices[1].name, "MX Master 3S");
        assert_eq!(snap.devices[1].battery, Some(85));
    }
}
