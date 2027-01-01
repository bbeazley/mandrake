use std::net::IpAddr;

pub mod client;
pub mod crypto;
pub mod declaration;
pub mod wire;

pub fn is_private_or_special_ip(ip: IpAddr) -> bool {
    mandrake_common::plugin_registry::is_special_or_private_ip(ip, true)
}
