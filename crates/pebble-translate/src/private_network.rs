/// Whether `host` (a URL's `host_str()`) is this machine or an address on a
/// private network. Self-hosted translation and model servers there rarely
/// have TLS and can't be reached through a remote proxy (#141), so endpoints
/// on such hosts may use plain `http://` and skip the global proxy.
///
/// Domain names count only when they cannot resolve in public DNS:
/// `localhost` and the names reserved for local use (`.localhost`, mDNS
/// `.local`, `.home.arpa`, `.internal`).
pub fn is_private_network_host(host: &str) -> bool {
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

    fn private_v4(ip: Ipv4Addr) -> bool {
        let [a, b, ..] = ip.octets();
        ip.is_loopback()
            || ip.is_private() // 10/8, 172.16/12, 192.168/16
            || ip.is_link_local() // 169.254/16
            || (a == 100 && (b & 0xc0) == 64) // 100.64/10 carrier-grade NAT, e.g. Tailscale
    }
    fn private_v6(ip: Ipv6Addr) -> bool {
        if let Some(v4) = ip.to_ipv4_mapped() {
            return private_v4(v4);
        }
        ip.is_loopback() || ip.is_unique_local() || ip.is_unicast_link_local()
    }

    // URLs write IPv6 hosts in brackets.
    let bare = host
        .strip_prefix('[')
        .and_then(|inner| inner.strip_suffix(']'))
        .unwrap_or(host);
    match bare.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => private_v4(ip),
        Ok(IpAddr::V6(ip)) => private_v6(ip),
        Err(_) => {
            let domain = host.trim_end_matches('.').to_ascii_lowercase();
            domain == "localhost"
                || [".localhost", ".local", ".home.arpa", ".internal"]
                    .iter()
                    .any(|suffix| domain.len() > suffix.len() && domain.ends_with(suffix))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn private(raw: &str) -> bool {
        let url = reqwest::Url::parse(raw).unwrap();
        is_private_network_host(url.host_str().unwrap())
    }

    #[test]
    fn this_machine_and_private_networks_count_as_private() {
        for raw in [
            "http://localhost:1188",
            "http://LOCALHOST",
            "http://ollama.localhost",
            "http://127.0.0.1",
            "http://127.4.5.6",
            "http://0x7f.1",
            "http://[::1]:11434",
            "http://10.0.0.8",
            "http://172.16.0.1",
            "http://172.31.255.254",
            "http://192.168.23.1:3425",
            "http://169.254.10.20",
            "http://100.64.0.1",
            "http://100.127.255.254",
            "http://[fd12:3456::1]",
            "http://[fe80::1]",
            "http://[::ffff:192.168.1.2]",
            "http://mac-studio.local:11434",
            "http://nas.home.arpa",
            "http://llm.corp.internal.",
        ] {
            assert!(private(raw), "{raw}");
        }
    }

    #[test]
    fn public_hosts_and_lookalikes_are_not_private() {
        for raw in [
            "http://api.example.com",
            "http://8.8.8.8",
            "http://172.32.0.1",
            "http://172.15.255.255",
            "http://192.169.0.1",
            "http://100.128.0.1",
            "http://100.63.255.255",
            "http://[2001:db8::1]",
            "http://[::ffff:8.8.8.8]",
            "http://localhost.evil.com",
            "http://127.0.0.1.evil.com",
            "http://evil.com/localhost",
            "http://local",
            "http://evillocal",
            "http://notinternal",
        ] {
            assert!(!private(raw), "{raw}");
        }
    }
}
