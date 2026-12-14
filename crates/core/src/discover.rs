// PassAny - https://github.com/Dyaln2012516/passany
// Copyright 2026 猛码 (mengma)
// Licensed under the Apache License, Version 2.0. See LICENSE and NOTICE.
// SPDX-License-Identifier: Apache-2.0

use std::net::{IpAddr, SocketAddr, ToSocketAddrs};

#[cfg(feature = "net")]
use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};

use crate::proto::PORT;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Nic {
    pub name: String,
    pub ip: IpAddr,
    pub wired: bool,
}

/// Prefer a non-loopback IPv4 address on a wired NIC. Falls back to any other IPv4.
pub fn choose_ip(nics: &[Nic]) -> Option<IpAddr> {
    let v4 = |n: &&Nic| !n.ip.is_loopback() && n.ip.is_ipv4();
    nics.iter()
        .find(|n| v4(n) && n.wired)
        .or_else(|| nics.iter().find(v4))
        .map(|n| n.ip)
}

pub fn parse_manual(text: &str) -> Option<SocketAddr> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    if let Ok(addr) = text.parse::<SocketAddr>() {
        return Some(addr);
    }
    let (host, port) = match text.rsplit_once(':') {
        Some((host, port)) if !port.is_empty() && !host.is_empty() => (host, port.parse().ok()?),
        _ => (text, PORT),
    };
    (host, port)
        .to_socket_addrs()
        .ok()?
        .find(|a| a.is_ipv4())
        .or_else(|| (host, port).to_socket_addrs().ok()?.next())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Peer {
    pub name: String,
    pub addr: SocketAddr,
    pub fingerprint: String,
}

#[cfg(feature = "net")]
pub struct Discovery {
    daemon: ServiceDaemon,
    rx: mdns_sd::Receiver<ServiceEvent>,
    fullname: String,
}

#[cfg(feature = "net")]
impl Discovery {
    pub fn start(instance: &str, ip: IpAddr, port: u16, fingerprint: &str) -> Result<Self, String> {
        let daemon = ServiceDaemon::new().map_err(|e| e.to_string())?;
        let rx = daemon
            .browse("_passany._udp.local.")
            .map_err(|e| e.to_string())?;
        let mut disc = Self {
            daemon,
            rx,
            fullname: String::new(),
        };
        disc.register(instance, ip, port, fingerprint)?;
        Ok(disc)
    }

    pub fn register(
        &mut self,
        instance: &str,
        ip: IpAddr,
        port: u16,
        fingerprint: &str,
    ) -> Result<(), String> {
        if !self.fullname.is_empty() {
            let _ = self.daemon.unregister(&self.fullname);
        }
        let host = format!("{instance}.local.");
        let props = [("fp", fingerprint), ("name", instance)];
        let info = ServiceInfo::new(
            "_passany._udp.local.",
            instance,
            &host,
            ip,
            port,
            &props[..],
        )
        .map_err(|e| e.to_string())?;
        self.fullname = info.get_fullname().to_string();
        self.daemon.register(info).map_err(|e| e.to_string())
    }

    pub fn poll(&self) -> Vec<Peer> {
        let mut out = Vec::new();
        while let Ok(event) = self.rx.try_recv() {
            let ServiceEvent::ServiceResolved(info) = event else {
                continue;
            };
            let fp = property(&info, "fp");
            let name = {
                let n = property(&info, "name");
                if n.is_empty() {
                    info.get_fullname().to_string()
                } else {
                    n
                }
            };
            let Some(ip) = info
                .get_addresses()
                .iter()
                .copied()
                .find(IpAddr::is_ipv4)
                .or_else(|| info.get_addresses().iter().copied().next())
            else {
                continue;
            };
            out.push(Peer {
                name,
                addr: SocketAddr::new(ip, info.get_port()),
                fingerprint: fp,
            });
        }
        out
    }
}

#[cfg(feature = "net")]
fn property(info: &ServiceInfo, key: &str) -> String {
    info.get_property_val_str(key).unwrap_or("").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    #[test]
    fn wired_wins_over_wifi_and_manual_parse() {
        let nics = vec![
            Nic {
                name: "wlan0".into(),
                ip: IpAddr::V4(Ipv4Addr::new(10, 0, 0, 5)),
                wired: false,
            },
            Nic {
                name: "lo".into(),
                ip: IpAddr::V4(Ipv4Addr::LOCALHOST),
                wired: true,
            },
            Nic {
                name: "eth0".into(),
                ip: IpAddr::V4(Ipv4Addr::new(10, 0, 0, 8)),
                wired: true,
            },
        ];
        assert_eq!(
            choose_ip(&nics),
            Some(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 8)))
        );
        let wifi_only = [Nic {
            name: "wlan0".into(),
            ip: IpAddr::V4(Ipv4Addr::new(10, 0, 0, 5)),
            wired: false,
        }];
        assert_eq!(
            choose_ip(&wifi_only),
            Some(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 5)))
        );

        let gone = [Nic {
            name: "wlan0".into(),
            ip: IpAddr::V4(Ipv4Addr::new(10, 1, 1, 2)),
            wired: false,
        }];
        assert_ne!(choose_ip(&nics), choose_ip(&gone));

        assert_eq!(
            parse_manual("127.0.0.1:9"),
            Some(SocketAddr::from((Ipv4Addr::LOCALHOST, 9)))
        );
        assert_eq!(parse_manual("127.0.0.1").unwrap().port(), PORT);
    }
}
