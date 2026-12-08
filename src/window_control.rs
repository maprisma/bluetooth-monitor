use std::sync::LazyLock;
use tokio::sync::watch;

static CLOSE: LazyLock<watch::Sender<bool>> = LazyLock::new(|| watch::channel(false).0);

pub fn subscribe_close() -> watch::Receiver<bool> {
    CLOSE.subscribe()
}

pub struct WindowControl;
#[zbus::interface(name = "io.github.ubruckhaus.BluetoothMonitor.Window")]
impl WindowControl {
    fn close(&self) {
        let _ = CLOSE.send_replace(true);
    }
}
