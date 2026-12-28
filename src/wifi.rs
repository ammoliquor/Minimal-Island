//! Wi-Fi: current network, scan, connect / disconnect (WinRT WiFiAdapter).
//! Runs on its own thread and only works when asked (the Wi-Fi panel is open), so it costs nothing while idle.
//!
//! Windows 11 only gives apps network names while Location services is on; without it the panel says so and
//! offers the Location settings page and Windows' own Wi-Fi list.

use std::sync::mpsc::{self, Receiver, Sender};

use windows::Devices::WiFi::{WiFiAccessStatus, WiFiAdapter, WiFiAvailableNetwork, WiFiConnectionStatus, WiFiReconnectionKind};
use windows::Networking::Connectivity::NetworkAuthenticationType;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::core::Result;

use crate::state::{Event, Notifier};

pub enum Cmd {
    /// Current network only (cheap).
    Status,
    Scan,
    Connect(String),
    Disconnect,
}

#[derive(Clone, Default)]
pub struct WifiNet {
    pub ssid: String,
    pub bars: u8,
    pub secure: bool,
}

#[derive(Clone, Default)]
pub struct WifiState {
    pub current: Option<String>,
    pub networks: Vec<WifiNet>,
    pub scanning: bool,
    pub status: String,
    /// Windows won't share Wi-Fi details: Location services is off.
    pub blocked: bool,
    pub no_adapter: bool,
}

pub struct Wifi {
    tx: Sender<Cmd>,
}

impl Wifi {
    pub fn start(out: Notifier) -> Wifi {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || run(rx, out));
        Wifi { tx }
    }

    pub fn send(&self, c: Cmd) {
        let _ = self.tx.send(c);
    }
}

struct Worker {
    adapter: Option<WiFiAdapter>,
    found: Vec<WiFiAvailableNetwork>,
    state: WifiState,
    out: Notifier,
}

fn run(rx: Receiver<Cmd>, out: Notifier) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let mut w = Worker { adapter: None, found: Vec::new(), state: WifiState::default(), out };
    while let Ok(cmd) = rx.recv() {
        if let Err(e) = w.handle(cmd) {
            w.state.scanning = false;
            w.state.status = format!("Wi-Fi error: {}", e.message());
            w.publish();
        }
    }
}

impl Worker {
    fn publish(&self) {
        self.out.send(Event::Wifi(self.state.clone()));
    }

    fn adapter(&mut self) -> Result<Option<WiFiAdapter>> {
        if self.adapter.is_none() {
            let access = WiFiAdapter::RequestAccessAsync()?.join()?;
            self.state.blocked = access != WiFiAccessStatus::Allowed;
            let list = WiFiAdapter::FindAllAdaptersAsync()?.join()?;
            self.adapter = list.into_iter().next();
            self.state.no_adapter = self.adapter.is_none();
        }
        Ok(self.adapter.clone())
    }

    fn current(&mut self, adapter: &WiFiAdapter) {
        self.state.current = adapter
            .NetworkAdapter()
            .and_then(|a| a.GetConnectedProfileAsync())
            .and_then(|op| op.join())
            .and_then(|p| p.ProfileName())
            .map(|n| n.to_string_lossy())
            .ok()
            .filter(|n| !n.is_empty());
    }

    fn handle(&mut self, cmd: Cmd) -> Result<()> {
        let Some(adapter) = self.adapter()? else {
            self.state.status = "No Wi-Fi adapter found".into();
            self.publish();
            return Ok(());
        };
        match cmd {
            Cmd::Status => {
                self.current(&adapter);
            }
            Cmd::Scan => {
                self.current(&adapter);
                self.state.scanning = true;
                self.state.status = "Scanning…".into();
                self.publish();
                let scanned = adapter.ScanAsync().and_then(|op| op.join());
                self.state.scanning = false;
                if scanned.is_err() {
                    self.state.blocked = true;
                }
                self.read_report(&adapter);
                self.state.status = if self.state.blocked && self.state.networks.is_empty() {
                    "Location services is off".into()
                } else if self.state.networks.is_empty() {
                    "No networks found".into()
                } else {
                    String::new()
                };
            }
            Cmd::Connect(ssid) => {
                let Some(net) = self.found.iter().find(|n| n.Ssid().is_ok_and(|s| s.to_string_lossy() == ssid)).cloned() else {
                    self.state.status = format!("{ssid} is out of range");
                    self.publish();
                    return Ok(());
                };
                self.state.status = format!("Connecting to {ssid}…");
                self.publish();
                let result = adapter.ConnectAsync(&net, WiFiReconnectionKind::Automatic)?.join()?;
                let status = result.ConnectionStatus()?;
                self.state.status = if status == WiFiConnectionStatus::Success {
                    String::new()
                } else if self.state.networks.iter().any(|n| n.ssid == ssid && n.secure) {
                    // Island can't type a password: let Windows' own list ask for it.
                    crate::util::shell_open("ms-availablenetworks:", "");
                    format!("{ssid} needs a password: finish in Windows' list")
                } else {
                    format!("Couldn't connect to {ssid}")
                };
                self.current(&adapter);
            }
            Cmd::Disconnect => {
                adapter.Disconnect()?;
                self.state.current = None;
                self.state.status = "Disconnected".into();
            }
        }
        self.publish();
        Ok(())
    }

    fn read_report(&mut self, adapter: &WiFiAdapter) {
        self.found.clear();
        let mut nets: Vec<WifiNet> = Vec::new();
        if let Ok(list) = adapter.NetworkReport().and_then(|r| r.AvailableNetworks()) {
            for n in list {
                let ssid = n.Ssid().map(|s| s.to_string_lossy()).unwrap_or_default();
                if ssid.is_empty() {
                    continue; // hidden network
                }
                let bars = n.SignalBars().unwrap_or(0);
                let auth = n.SecuritySettings().and_then(|s| s.NetworkAuthenticationType()).unwrap_or(NetworkAuthenticationType::None);
                let secure = !(auth == NetworkAuthenticationType::Open80211 || auth == NetworkAuthenticationType::None);
                // Several access points can share a name: keep the strongest.
                match nets.iter_mut().find(|x| x.ssid == ssid) {
                    Some(x) if x.bars >= bars => continue,
                    Some(x) => {
                        x.bars = bars;
                        self.found.retain(|f| f.Ssid().map(|s| s.to_string_lossy()).unwrap_or_default() != ssid);
                    }
                    None => nets.push(WifiNet { ssid: ssid.clone(), bars, secure }),
                }
                self.found.push(n);
            }
        }
        let current = self.state.current.clone();
        nets.sort_by(|a, b| {
            let ca = Some(&a.ssid) == current.as_ref();
            let cb = Some(&b.ssid) == current.as_ref();
            cb.cmp(&ca).then(b.bars.cmp(&a.bars)).then(a.ssid.cmp(&b.ssid))
        });
        if !nets.is_empty() {
            self.state.blocked = false;
        }
        self.state.networks = nets;
    }
}
