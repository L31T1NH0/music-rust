//! Match Go's ProxyFromEnvironment instead of ureq's different ALL_PROXY/NO_PROXY rules.
use std::net::IpAddr;
#[derive(Default)]
pub struct Settings {
    pub http: String,
    pub https: String,
    pub no_proxy: String,
    pub cgi: bool,
}
impl Settings {
    pub fn from_env() -> Self {
        let first = |upper, lower| {
            std::env::var(upper)
                .ok()
                .filter(|v| !v.is_empty())
                .or_else(|| std::env::var(lower).ok())
                .unwrap_or_default()
        };
        Self {
            http: first("HTTP_PROXY", "http_proxy"),
            https: first("HTTPS_PROXY", "https_proxy"),
            no_proxy: first("NO_PROXY", "no_proxy"),
            cgi: std::env::var_os("REQUEST_METHOD").is_some_and(|s| !s.is_empty()),
        }
    }
    pub fn select(&self, target: &str) -> Result<Option<String>, String> {
        let url = url::Url::parse(target).map_err(|_| "API de música indisponível")?;
        let raw = match url.scheme() {
            "http" => &self.http,
            "https" => &self.https,
            _ => return Ok(None),
        };
        if raw.is_empty() {
            return Ok(None);
        }
        let normalized = if url::Url::parse(raw).is_ok_and(|u| u.has_host()) {
            raw.clone()
        } else {
            format!("http://{raw}")
        };
        let Ok(proxy) = url::Url::parse(&normalized) else {
            return Ok(None);
        };
        if url.scheme() == "http" && self.cgi {
            return Err("API de música indisponível".into());
        }
        let uri = target.parse::<ureq::http::Uri>().ok();
        let host = uri
            .as_ref()
            .and_then(|u| u.host())
            .or_else(|| url.host_str())
            .unwrap_or_default()
            .trim_start_matches('[')
            .trim_end_matches(']');
        let ip = host.parse::<IpAddr>().ok().map(|p| p.to_canonical());
        if host == "localhost" || ip.is_some_and(|p| p.is_loopback()) {
            return Ok(None);
        }
        let port = uri
            .as_ref()
            .and_then(|u| u.authority())
            .and_then(|a| a.port())
            .map(|p| p.as_str().to_owned())
            .unwrap_or_else(|| if url.scheme() == "https" { "443" } else { "80" }.into());
        for entry in self.no_proxy.split(',') {
            let entry = entry.trim().to_lowercase();
            if entry.is_empty() {
                continue;
            }
            if entry == "*" {
                return Ok(None);
            }
            if let Some((net, prefix)) = entry.split_once('/')
                && let (Ok(net), Ok(prefix), Some(ip)) =
                    (net.parse::<IpAddr>(), prefix.parse::<u32>(), ip)
                && cidr(net, ip, prefix)
            {
                return Ok(None);
            }
            let (domain, match_port) = split_port(&entry);
            if !match_port.is_empty() && match_port != port {
                continue;
            }
            if let Ok(address) = domain.parse::<IpAddr>() {
                if Some(address.to_canonical()) == ip {
                    return Ok(None);
                }
                continue;
            }
            if ip.is_some() || domain.is_empty() {
                continue;
            }
            let domain = domain.strip_prefix("*.").map_or(domain, |d| d);
            let subdomains_only = entry.starts_with('.') || entry.starts_with("*.");
            let domain = domain.trim_start_matches('.');
            let domain = match url::Host::parse(domain) {
                Ok(host) => host.to_string(),
                Err(_) => domain.to_owned(),
            };
            let host = host.to_lowercase();
            if (!subdomains_only && host == domain) || host.ends_with(&format!(".{domain}")) {
                return Ok(None);
            }
        }
        Ok(Some(proxy.to_string().trim_end_matches('/').into()))
    }
}
fn split_port(entry: &str) -> (&str, &str) {
    if let Some(rest) = entry.strip_prefix('[')
        && let Some((host, port)) = rest.split_once("]:")
    {
        return (host, port);
    }
    if entry.bytes().filter(|&b| b == b':').count() == 1
        && let Some((host, port)) = entry.split_once(':')
    {
        return (host, port);
    }
    (entry, "")
}
fn cidr(net: IpAddr, ip: IpAddr, prefix: u32) -> bool {
    let (network, address, bits) = match (net, ip) {
        (IpAddr::V4(n), IpAddr::V4(a)) => (u128::from(u32::from(n)), u128::from(u32::from(a)), 32),
        (IpAddr::V6(n), IpAddr::V6(a)) => (u128::from(n), u128::from(a), 128),
        (IpAddr::V6(n), IpAddr::V4(a)) => (u128::from(n), u128::from(a.to_ipv6_mapped()), 128),
        _ => return false,
    };
    if prefix > bits {
        return false;
    }
    let mask = if prefix == 0 {
        0
    } else {
        u128::MAX << (bits - prefix)
    };
    network & mask == address & mask
}
