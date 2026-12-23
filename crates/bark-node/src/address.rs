//! Whether this machine has an address.

use std::io::ErrorKind;
use std::net::{IpAddr, UdpSocket};

/// Only an address of this machine can be bound. Any other failure says nothing about that.
pub fn has_address(ip: IpAddr) -> bool {
    match UdpSocket::bind((ip, 0)) {
        Ok(_) => true,
        Err(error) => error.kind() != ErrorKind::AddrNotAvailable,
    }
}
