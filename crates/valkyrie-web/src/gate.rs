//! The host listener's gate (ADR-0026 §2): who may reach this machine's web
//! server over the tailnet at all. Every accepted connection is looked up with
//! `tailscale whois --json`, cached per peer for a minute, and let on only when
//! the caller's node is owned by the same Tailscale login as this machine, has
//! no tags, and isn't shared in from another tailnet.
//!
//! Passing the gate doesn't make a caller the user: `/ws` still wants a device
//! token of this host, which only ADR-0009's code pairing hands out. WhoIs names
//! a machine and its owner, and every process on that machine (agents too)
//! looks the same to it.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How long one peer's answer is trusted.
pub const CACHE_FOR: Duration = Duration::from_secs(60);

/// This machine on its tailnet, as the gate and the listener need it.
#[derive(Debug, Clone, PartialEq)]
pub struct Me {
    /// The Tailscale login that owns this node.
    pub login: String,
    /// The node's tailnet addresses (100.x and fd7a:), the only ones the host
    /// listener binds.
    pub ips: Vec<IpAddr>,
}

/// `tailscale status --json`: this node's owner and addresses. None while
/// logged out, or for a tagged node (which has no owner to compare against).
pub fn parse_me(status: &serde_json::Value) -> Option<Me> {
    let me = &status["Self"];
    if me["Tags"].as_array().is_some_and(|t| !t.is_empty()) {
        return None;
    }
    let user = me["UserID"]
        .as_u64()
        .map(|id| id.to_string())
        .or_else(|| me["UserID"].as_str().map(str::to_owned))?;
    let login = status["User"][&user]["LoginName"].as_str()?.trim();
    let ips: Vec<IpAddr> = me["TailscaleIPs"]
        .as_array()?
        .iter()
        .filter_map(|ip| ip.as_str()?.parse().ok())
        .filter(is_tailnet)
        .collect();
    (!login.is_empty() && !ips.is_empty()).then(|| Me {
        login: login.to_owned(),
        ips,
    })
}

/// A Tailscale address: CGNAT 100.64.0.0/10, or the fd7a:115c:a1e0::/48 ULA.
pub fn is_tailnet(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            a == 100 && (64..128).contains(&b)
        }
        IpAddr::V6(v6) => {
            let s = v6.segments();
            s[0] == 0xfd7a && s[1] == 0x115c && s[2] == 0xa1e0
        }
    }
}

/// The caller, from `tailscale whois --json <ip:port>`.
#[derive(Debug, Clone, PartialEq)]
pub struct Caller {
    /// The node's name, for the log and the device's pairing name.
    pub node: String,
    pub login: String,
    pub tagged: bool,
    /// Shared in from another tailnet (`Node.Sharer` set).
    pub shared: bool,
}

pub fn parse_whois(whois: &serde_json::Value) -> Option<Caller> {
    let node = &whois["Node"];
    let name = node["ComputedName"]
        .as_str()
        .filter(|n| !n.is_empty())
        .or_else(|| node["Name"].as_str())?
        .trim_end_matches('.');
    let name = name.split('.').next().unwrap_or(name).to_owned();
    let sharer = &node["Sharer"];
    Some(Caller {
        node: name,
        login: whois["UserProfile"]["LoginName"]
            .as_str()
            .unwrap_or("")
            .trim()
            .to_owned(),
        tagged: node["Tags"].as_array().is_some_and(|t| !t.is_empty()),
        shared: !(sharer.is_null() || sharer.as_u64() == Some(0) || sharer.as_str() == Some("")),
    })
}

/// What the gate decided, with the reason a refusal is logged with.
#[derive(Debug, Clone, PartialEq)]
pub enum Verdict {
    In { node: String },
    Out(String),
}

pub fn judge(me: &Me, caller: Option<&Caller>) -> Verdict {
    let Some(c) = caller else {
        return Verdict::Out("tailscale doesn't know the caller".into());
    };
    let why = if c.tagged {
        "a tagged node, with no user behind it"
    } else if c.shared {
        "shared in from another tailnet"
    } else if c.login.is_empty() || !c.login.eq_ignore_ascii_case(&me.login) {
        "owned by another login"
    } else {
        return Verdict::In {
            node: c.node.clone(),
        };
    };
    Verdict::Out(format!("{}: {why}", c.node))
}

/// The gate with its cache. `whois` and `me` are the lookups, injected so tests
/// need no Tailscale.
pub struct Gate {
    cache: Mutex<HashMap<IpAddr, (Verdict, Instant)>>,
}

impl Default for Gate {
    fn default() -> Self {
        Gate::new()
    }
}

impl Gate {
    pub fn new() -> Gate {
        Gate {
            cache: Mutex::new(HashMap::new()),
        }
    }

    /// The verdict on `peer`, from the cache when it's fresh. Cached by address,
    /// not port: a node's connections share one answer.
    pub fn check(
        &self,
        peer: SocketAddr,
        me: &Me,
        whois: impl FnOnce(SocketAddr) -> Option<Caller>,
    ) -> Verdict {
        let now = Instant::now();
        if let Some((v, at)) = self.cache.lock().unwrap().get(&peer.ip())
            && now.duration_since(*at) < CACHE_FOR
        {
            return v.clone();
        }
        let verdict = if is_tailnet(&peer.ip()) {
            judge(me, whois(peer).as_ref())
        } else {
            Verdict::Out(format!("{} isn't a tailnet address", peer.ip()))
        };
        let mut cache = self.cache.lock().unwrap();
        cache.retain(|_, (_, at)| now.duration_since(*at) < CACHE_FOR);
        cache.insert(peer.ip(), (verdict.clone(), now));
        verdict
    }
}

/// `tailscale whois --json`, through `cli` (`tailscale::command()`).
pub fn whois(mut cli: Command, peer: SocketAddr) -> Option<Caller> {
    let out = cli
        .args(["whois", "--json", &peer.to_string()])
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    parse_whois(&serde_json::from_slice(&out.stdout).ok()?)
}

/// This machine, through `cli` (`tailscale::command()`).
pub fn me(mut cli: Command) -> Option<Me> {
    let out = cli
        .args(["status", "--json"])
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    parse_me(&serde_json::from_slice(&out.stdout).ok()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn me() -> Me {
        Me {
            login: "user@example.com".into(),
            ips: vec!["100.101.1.2".parse().unwrap()],
        }
    }

    fn whois_of(
        login: &str,
        tags: serde_json::Value,
        sharer: serde_json::Value,
    ) -> serde_json::Value {
        json!({
            "Node": {"Name": "laptop.tail1.ts.net.", "ComputedName": "laptop", "Tags": tags, "Sharer": sharer},
            "UserProfile": {"LoginName": login, "DisplayName": "U"}
        })
    }

    #[test]
    fn reads_this_node_from_status() {
        let status = json!({
            "Self": {"UserID": 42, "TailscaleIPs": ["100.101.1.2", "fd7a:115c:a1e0::1", "192.168.1.5"]},
            "User": {"42": {"LoginName": "user@example.com"}}
        });
        let me = parse_me(&status).unwrap();
        assert_eq!(me.login, "user@example.com");
        assert_eq!(
            me.ips,
            vec![
                "100.101.1.2".parse::<IpAddr>().unwrap(),
                "fd7a:115c:a1e0::1".parse().unwrap()
            ],
            "only tailnet addresses, never a LAN one"
        );
        // Logged out, or a tagged node: nothing to bind, no owner to match.
        assert_eq!(
            parse_me(
                &json!({"Self": {"UserID": 42, "TailscaleIPs": []}, "User": {"42": {"LoginName": "u"}}})
            ),
            None
        );
        let tagged = json!({
            "Self": {"UserID": 42, "Tags": ["tag:server"], "TailscaleIPs": ["100.101.1.2"]},
            "User": {"42": {"LoginName": "user@example.com"}}
        });
        assert_eq!(parse_me(&tagged), None);
    }

    #[test]
    fn tells_tailnet_addresses() {
        for ip in ["100.64.0.1", "100.127.255.255", "fd7a:115c:a1e0:ab12::1"] {
            assert!(is_tailnet(&ip.parse().unwrap()), "{ip}");
        }
        for ip in [
            "100.128.0.1",
            "100.63.0.1",
            "127.0.0.1",
            "0.0.0.0",
            "192.168.1.5",
            "::1",
            "fd7a:115c:a1e1::1",
        ] {
            assert!(!is_tailnet(&ip.parse().unwrap()), "{ip}");
        }
    }

    #[test]
    fn reads_whois() {
        let c = parse_whois(&whois_of("user@example.com", json!(null), json!(null))).unwrap();
        assert_eq!(
            c,
            Caller {
                node: "laptop".into(),
                login: "user@example.com".into(),
                tagged: false,
                shared: false
            }
        );
        let no_computed =
            json!({"Node": {"Name": "phone.tail1.ts.net."}, "UserProfile": {"LoginName": "u"}});
        assert_eq!(parse_whois(&no_computed).unwrap().node, "phone");
        assert!(
            parse_whois(&whois_of("u", json!(["tag:ci"]), json!(null)))
                .unwrap()
                .tagged
        );
        assert!(
            parse_whois(&whois_of("u", json!(null), json!(77)))
                .unwrap()
                .shared
        );
        assert!(
            !parse_whois(&whois_of("u", json!([]), json!(0)))
                .unwrap()
                .shared
        );
        assert_eq!(parse_whois(&json!({})), None);
    }

    #[test]
    fn lets_in_only_the_same_login_untagged_not_shared() {
        let judge_of = |w| judge(&me(), parse_whois(&w).as_ref());
        assert_eq!(
            judge_of(whois_of("User@Example.com", json!(null), json!(null))),
            Verdict::In {
                node: "laptop".into()
            }
        );
        for (w, why) in [
            (
                whois_of("other@example.com", json!(null), json!(null)),
                "another login",
            ),
            (whois_of("", json!(null), json!(null)), "another login"),
            (
                whois_of("tagged-devices", json!(["tag:server"]), json!(null)),
                "tagged",
            ),
            // A node shared in shows its owner's login, which may even match.
            (
                whois_of("user@example.com", json!(null), json!(9)),
                "shared",
            ),
        ] {
            match judge_of(w) {
                Verdict::Out(reason) => assert!(reason.contains(why), "{reason}"),
                v => panic!("let in: {v:?}"),
            }
        }
        assert!(matches!(judge(&me(), None), Verdict::Out(_)));
    }

    #[test]
    fn caches_per_peer_for_a_minute() {
        let gate = Gate::new();
        let peer: SocketAddr = "100.100.5.5:41000".parse().unwrap();
        let calls = std::cell::Cell::new(0);
        let lookup = |_| {
            calls.set(calls.get() + 1);
            parse_whois(&whois_of("user@example.com", json!(null), json!(null)))
        };
        assert!(matches!(
            gate.check(peer, &me(), lookup),
            Verdict::In { .. }
        ));
        // Another connection from the same node: the cached answer.
        let again: SocketAddr = "100.100.5.5:41001".parse().unwrap();
        assert!(matches!(
            gate.check(again, &me(), lookup),
            Verdict::In { .. }
        ));
        assert_eq!(calls.get(), 1);
        // Not a tailnet address: refused without asking.
        let lan: SocketAddr = "192.168.1.9:5000".parse().unwrap();
        assert!(matches!(gate.check(lan, &me(), lookup), Verdict::Out(_)));
        assert_eq!(calls.get(), 1);
    }
}
