//! Startup address contract shared by the Native service launchers.
use std::{
    ffi::{CStr, c_char, c_int},
    net::{Ipv4Addr, SocketAddrV4},
};

pub const USAGE: &str = "usage: service [--listen IPV4:PORT] or service PORT";

fn port(text: &[u8]) -> Result<u16, &'static str> {
    if !text.is_empty() && text.iter().all(u8::is_ascii_digit)
        && let Ok(port) = std::str::from_utf8(text).unwrap().parse()
    {
        return Ok(port);
    }
    Err("expected a decimal TCP port between 0 and 65535")
}

fn parse(args: &[&[u8]]) -> Result<SocketAddrV4, &'static str> {
    match args {
        [] => Ok(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 8000)),
        [text] => Ok(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port(text)?)),
        [b"--listen", text] => {
            let text = std::str::from_utf8(text).map_err(|_| "expected an IPv4 literal and port")?;
            let (host, number) = text.split_once(':').ok_or("expected an IPv4 literal and port")?;
            let host = host.parse().map_err(|_| "expected an IPv4 literal")?;
            Ok(SocketAddrV4::new(host, port(number.as_bytes())?))
        }
        _ => Err("invalid listener arguments"),
    }
}

/// Decode the listener arguments passed to a Native service entry point.
///
/// # Safety
/// When argc is 2 or 3, argv must contain argc readable pointers to C strings.
pub unsafe fn from_argv(argc: c_int, argv: *const *const c_char) -> Result<SocketAddrV4, &'static str> {
    let argument = |i| unsafe { CStr::from_ptr(*argv.add(i)).to_bytes() };
    match argc {
        1 => parse(&[]),
        2 if !argv.is_null() => parse(&[argument(1)]),
        3 if !argv.is_null() => parse(&[argument(1), argument(2)]),
        _ => Err("invalid listener arguments"),
    }
}

pub fn bind(address: SocketAddrV4) -> Result<super::Listener, String> {
    super::bind_address(address).map_err(|error| format!("service: cannot bind IPv4 {address}: {error}"))
}

#[cfg(test)]
mod tests {
    use super::parse;

    #[test]
    fn ipv4_listen_arguments() {
        assert_eq!(parse(&[]).unwrap().to_string(), "127.0.0.1:8000");
        assert_eq!(parse(&[b"0"]).unwrap().to_string(), "127.0.0.1:0");
        assert_eq!(parse(&[b"--listen", b"0.0.0.0:65535"]).unwrap().to_string(), "0.0.0.0:65535");
        assert_eq!(parse(&[b"--listen", b"172.18.0.2:80"]).unwrap().to_string(), "172.18.0.2:80");
        for text in [b"::1:8080".as_slice(), b"[::ffff:127.0.0.1]:80", b"localhost:80",
                     b"127.0.0.256:80", b"127.1:80", b"127.00.0.1:80", b"127.0.0.1",
                     b"127.0.0.1:", b"127.0.0.1:65536", b"127.0.0.1:+80", b"127.0.0.1:-1",
                     b"127.0.0.1:80 ", b" 127.0.0.1:80", b"127.0.0.1:80:90"] {
            assert!(parse(&[b"--listen", text]).is_err(), "{text:?}");
        }
        assert!(parse(&[b"--listen"]).is_err());
        assert!(parse(&[b"9000", b"extra"]).is_err());
        assert!(parse(&[b"-1"]).is_err());
    }
}
