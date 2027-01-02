//! UDP socket binding for sources that open their own QUIC connections.
use socket2::{Domain, Protocol, Socket, Type};
use std::{
    io,
    net::{IpAddr, SocketAddr, UdpSocket},
};
use xd_core::lane::Binding;

/// Opens a nonblocking UDP socket on the lane's selected address and interface.
///
/// # Errors
/// The address family does not match, the address cannot be bound, or this platform cannot bind
/// the requested interface.
pub fn bind_udp(binding: &Binding, remote: IpAddr) -> io::Result<UdpSocket> {
    let local = binding.address.unwrap_or_else(|| unspecified(remote));
    if local.is_ipv4() != remote.is_ipv4() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "local and remote address families differ",
        ));
    }
    let domain = if remote.is_ipv4() {
        Domain::IPV4
    } else {
        Domain::IPV6
    };
    let socket = Socket::new(domain, Type::DGRAM, Some(Protocol::UDP))?;
    if let Some(device) = binding.device.as_deref() {
        bind_device(&socket, device)?;
    }
    socket.bind(&SocketAddr::new(local, 0).into())?;
    socket.set_nonblocking(true)?;
    Ok(socket.into())
}

fn unspecified(remote: IpAddr) -> IpAddr {
    if remote.is_ipv4() {
        IpAddr::from([0, 0, 0, 0])
    } else {
        IpAddr::from([0, 0, 0, 0, 0, 0, 0, 0])
    }
}

fn bind_device(socket: &Socket, device: &str) -> io::Result<()> {
    if device.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "interface name is empty",
        ));
    }
    bind_device_platform(socket, device)
}

#[cfg(any(target_os = "android", target_os = "fuchsia", target_os = "linux"))]
fn bind_device_platform(socket: &Socket, device: &str) -> io::Result<()> {
    socket.bind_device(Some(device.as_bytes()))
}

#[cfg(not(any(target_os = "android", target_os = "fuchsia", target_os = "linux")))]
fn bind_device_platform(_socket: &Socket, _device: &str) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "interface binding is unavailable",
    ))
}
