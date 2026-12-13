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
        own_via(ip, UdpSocket::bind((any, 0)))
    }
}

/// [`Resolver::is_own`] on a socket that was bound already. A socket that
/// cannot be made says nothing, so the address counts as own (fail closed);
/// no route to it means it is not ours. A family this machine does not have
/// (`EAFNOSUPPORT`, IPv6 switched off) means the address is not ours either.
fn own_via(ip: Ip, bound: io::Result<UdpSocket>) -> bool {
    let socket = match bound {
        Ok(socket) => socket,
        Err(e) => return e.raw_os_error() != Some(libc::EAFNOSUPPORT),
    };
    socket
        .connect((ip, 9))
        .and_then(|()| socket.local_addr())
        .is_ok_and(|local| local.ip() == ip)
}

fn v4_local(a: Ipv4Addr) -> bool {
    let [first, second, third, _] = a.octets();
    a.is_unspecified()
        || a.is_loopback()
        || a.is_private()
        || a.is_link_local()
        || a.is_broadcast()
        || a.is_multicast()
        || first == 0
        || (first == 100 && (64..128).contains(&second))
        || (first == 192 && second == 0 && third == 0)
        || (first == 198 && (18..20).contains(&second))
        || first >= 240
}

fn v4_of(high: u16, low: u16) -> Ipv4Addr {
    Ipv4Addr::new((high >> 8) as u8, high as u8, (low >> 8) as u8, low as u8)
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
            let tail = v4_of(s[6], s[7]);
            let embedded = (s[..5] == [0; 5] && matches!(s[5], 0 | 0xffff))
                || (s[0] == 0x64 && s[1] == 0xff9b && s[2..6] == [0; 4]);
            // 6to4 holds the IPv4 in segments 1-2; Teredo, the server in 2-3
            // and the client (inverted) in 6-7.
            let six_to_four = s[0] == 0x2002 && v4_local(v4_of(s[1], s[2]));
            let teredo = s[0] == 0x2001
                && s[1] == 0
                && (v4_local(v4_of(s[2], s[3])) || v4_local(v4_of(!s[6], !s[7])));
            a.is_unspecified()
                || a.is_loopback()
                || a.is_multicast()
                || s[0] & 0xffc0 == 0xfe80
                || s[0] & 0xffc0 == 0xfec0
                || s[0] & 0xfe00 == 0xfc00
                || (s[0] == 0x64 && s[1] == 0xff9b && s[2] == 1)
                || (embedded && v4_local(tail))
                || six_to_four
                || teredo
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

    // Review round 2: more ranges that are not the public internet.
    #[test]
    fn reserved_and_embedded_ranges_are_local() {
        for text in [
            "192.0.0.8",
            "198.18.0.1",
            "198.19.255.255",
            "240.0.0.1",
            "250.1.2.3",
            "fec0::1",
            "64:ff9b:1::1",
            "2002:7f00:1::1",
            "2002:0a00:1::",
            "2001::7f00:1:0:0",
        ] {
            assert!(is_local(ip(text)), "{text}");
        }
        for text in [
            "198.20.0.1",
            "239.0.0.1",
            "2002:0808:0808::1",
            "2001:db8::1",
        ] {
            assert_eq!(is_local(ip(text)), text == "239.0.0.1", "{text}");
        }
    }

    // A socket that cannot be made says nothing: the address is refused.
    #[test]
    fn is_own_fails_closed_when_the_socket_cannot_be_made() {
        let broken = Err(io::Error::other("no socket"));
        assert!(own_via(ip("203.0.113.7"), broken));
        let socket = UdpSocket::bind("127.0.0.1:0");
        assert!(!own_via(ip("203.0.113.7"), socket));
    }

    // S1h: a machine with IPv6 off cannot make a v6 socket (EAFNOSUPPORT):
    // that says the v6 address is not its own. Any other failure stays closed.
    #[test]
    fn is_own_treats_eafnosupport_as_not_own_and_every_other_error_as_own() {
        let v6 = ip("2001:db8::7");
        let no_family = || Err(io::Error::from_raw_os_error(libc::EAFNOSUPPORT));
        assert!(!own_via(v6, no_family()));
        for errno in [libc::EMFILE, libc::EACCES, libc::ENOBUFS] {
            let other = Err(io::Error::from_raw_os_error(errno));
            assert!(own_via(v6, other), "errno {errno}");
        }
    }

    // S1h (design 11.7): real Teredo (2001:0::/32) addresses. The server sits
    // in segments 2-3 and the client, with every bit flipped, in 6-7.
    #[test]
    fn teredo_with_a_local_server_or_a_local_client_is_local() {
        for text in [
            // public server 8.8.8.8, client ffff:ffff flipped = 255.255.255.255
            "2001:0:808:808::",
            // server 127.0.0.1, client flipped f7ff:fffe = 8.0.0.1 (public)
            "2001:0:7f00:1:0:0:f7ff:fffe",
            // server 10.0.0.1, public client 8.8.8.8 flipped = f7f7:f7f7
            "2001:0:a00:1::f7f7:f7f7",
            // public server, client flipped 3f57:fffe = 192.168.0.1 (private)
            "2001:0:808:808::3f57:fffe",
        ] {
            assert!(is_local(ip(text)), "{text}");
        }
        // public server 8.8.8.8 and public client 8.8.4.4 (flipped f7f7:fbfb)
        assert!(!is_local(ip("2001:0:808:808::f7f7:fbfb")));
    }

    #[test]
    fn the_system_resolver_knows_loopback_as_its_own_and_asks_no_one() {
        assert!(SystemResolver.is_own(ip("127.0.0.1")));
        assert!(!SystemResolver.is_own(ip("203.0.113.7")));
        let literal = SystemResolver.lookup("127.0.0.1").unwrap();
        assert_eq!(literal, [ip("127.0.0.1")]);
    }
}
