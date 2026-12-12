//! Where a host name leads: the address policy of the network step and the
//! resolver it uses. The resolver is a trait so tests never touch DNS.

use std::fmt::Debug;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, ToSocketAddrs, UdpSocket};

/// An address, as the system resolver gives it.
pub type Ip = IpAddr;

/// Looks a host name up. Blocking: the caller runs it off the async threads.
pub trait Resolver: Debug + Send + Sync {
    fn lookup(&self, host: &str) -> io::Result<Vec<Ip>>;
    /// Whether `ip` is an address of one of this machine's own interfaces.
    fn is_own(&self, ip: Ip) -> bool;
}

/// `getaddrinfo` through the standard library.
#[derive(Debug)]
pub struct SystemResolver;

impl Resolver for SystemResolver {
    fn lookup(&self, host: &str) -> io::Result<Vec<Ip>> {
        Ok((host, 0).to_socket_addrs()?.map(|a| a.ip()).collect())
    }

    /// A UDP `connect` sends nothing; it only makes the kernel pick the source
    /// address for the route. For an address of this machine the route is the
    /// local one and the source is that same address. No route is not "own".
    fn is_own(&self, ip: Ip) -> bool {
        let any: Ip = match ip {
            Ip::V4(_) => Ipv4Addr::UNSPECIFIED.into(),
            Ip::V6(_) => Ipv6Addr::UNSPECIFIED.into(),
        };
        UdpSocket::bind((any, 0))
            .and_then(|socket| {
                socket.connect((ip, 9))?;
                socket.local_addr()
            })
            .is_ok_and(|local| local.ip() == ip)
    }
}

fn v4_local(a: Ipv4Addr) -> bool {
    let [first, second, ..] = a.octets();
    a.is_unspecified()
        || a.is_loopback()
        || a.is_private()
        || a.is_link_local()
        || a.is_broadcast()
        || a.is_multicast()
        || first == 0
        || (first == 100 && (64..128).contains(&second))
}

/// Whether `ip` is in a range that is not the public internet: loopback,
/// unspecified, link-local, private (RFC 1918 and fc00::/7), CGNAT
/// (100.64/10) and multicast, also when an IPv6 address carries an IPv4 one
/// (`::ffff:a.b.c.d`, `::a.b.c.d`, `64:ff9b::a.b.c.d`).
pub fn is_local(ip: Ip) -> bool {
    match ip {
        Ip::V4(a) => v4_local(a),
        Ip::V6(a) => {
            let s = a.segments();
            let tail = Ipv4Addr::new((s[6] >> 8) as u8, s[6] as u8, (s[7] >> 8) as u8, s[7] as u8);
            let embedded = (s[..5] == [0; 5] && matches!(s[5], 0 | 0xffff))
                || (s[0] == 0x64 && s[1] == 0xff9b && s[2..6] == [0; 4]);
            a.is_unspecified()
                || a.is_loopback()
                || a.is_multicast()
                || s[0] & 0xffc0 == 0xfe80
                || s[0] & 0xfe00 == 0xfc00
                || (embedded && v4_local(tail))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(text: &str) -> Ip {
        text.parse().unwrap()
    }

    // Review (judgment day): a host that resolves to a local range is refused.
    #[test]
    fn local_ranges_are_local() {
        for text in [
            "127.0.0.1",
            "127.255.0.9",
            "0.0.0.0",
            "0.1.2.3",
            "10.0.0.1",
            "172.16.0.1",
            "172.31.255.255",
            "192.168.0.1",
            "169.254.169.254",
            "100.64.0.1",
            "100.127.255.255",
            "224.0.0.1",
            "255.255.255.255",
            "::1",
            "::",
            "fe80::1",
            "febf::1",
            "fc00::1",
            "fdff::1",
            "ff02::1",
            "::ffff:127.0.0.1",
            "::ffff:192.168.1.1",
            "::127.0.0.1",
            "64:ff9b::a00:1",
        ] {
            assert!(is_local(ip(text)), "{text}");
        }
    }

    #[test]
    fn public_addresses_are_not_local() {
        for text in [
            "8.8.8.8",
            "93.184.216.34",
            "203.0.113.7",
            "172.15.0.1",
            "172.32.0.1",
            "100.63.255.255",
            "100.128.0.1",
            "2001:db8::1",
            "2606:4700::1111",
            "::ffff:8.8.8.8",
            "64:ff9b::808:808",
        ] {
            assert!(!is_local(ip(text)), "{text}");
        }
    }

    #[test]
    fn the_system_resolver_knows_loopback_as_its_own_and_asks_no_one() {
        assert!(SystemResolver.is_own(ip("127.0.0.1")));
        assert!(!SystemResolver.is_own(ip("203.0.113.7")));
        let literal = SystemResolver.lookup("127.0.0.1").unwrap();
        assert_eq!(literal, [ip("127.0.0.1")]);
    }
}
