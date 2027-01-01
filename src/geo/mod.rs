//! Which country and which network an IP address belongs to.
//!
//! The answers come from data inside the program, so no address is ever sent to
//! a lookup service. `examples/pack.rs` writes the files read here.

pub(crate) mod fiber;
mod flags;
mod networks;
mod world;

pub use flags::{Country, FLAG_SIZE};
pub use networks::edition;
pub use world::{ASPECT as MAP_ASPECT, BOTTOM_LATITUDE, TOP_LATITUDE, World, world};

use crate::i18n::Language;
use std::net::IpAddr;

/// Credit required by the license of the network data.
pub const CREDIT: &str = "IP data by DB-IP.com";

/// Credit for the translated country names.
pub const NAMES_CREDIT: &str = "Country names by Unicode CLDR";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Place {
    pub country: Option<Country>,
    pub network: Option<Network>,
}

/// An autonomous system: a company, provider or university that runs its own
/// part of the internet.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Network {
    pub number: u32,
    pub name: &'static str,
}

pub fn place(address: IpAddr) -> Place {
    if is_local(address) {
        return Place::default();
    }
    let Some((country, network)) = networks::find(address) else { return Place::default() };
    Place { country: Country::by_code(country), network }
}

/// One line in English, such as "Cloudflare, Inc. (AS13335), United States".
pub fn describe(address: IpAddr) -> String {
    if is_local(address) {
        return "Local network".to_owned();
    }
    let place = place(address);
    let network = place.network.map(|network| format!("{} (AS{})", network.name, network.number));
    let country = place.country.map(|country| country.name(Language::English).to_owned());
    match (network, country) {
        (Some(network), Some(country)) => format!("{network}, {country}"),
        (Some(only), None) | (None, Some(only)) => only,
        (None, None) => address.to_string(),
    }
}

/// Addresses that only mean something inside a home, office or provider network.
pub fn is_local(address: IpAddr) -> bool {
    match address.to_canonical() {
        IpAddr::V4(ip) => {
            let carrier_nat = ip.octets()[0] == 100 && ip.octets()[1] & 0xc0 == 64;
            let special = ip.is_loopback() || ip.is_unspecified() || ip.is_broadcast() || ip.is_multicast();
            ip.is_private() || ip.is_link_local() || carrier_nat || special
        }
        IpAddr::V6(ip) => {
            let special = ip.is_loopback() || ip.is_unspecified() || ip.is_multicast();
            ip.is_unique_local() || ip.is_unicast_link_local() || special
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(address: &str) -> Place {
        place(address.parse().unwrap())
    }

    #[test]
    fn knows_well_known_networks() {
        for (address, number, name) in [
            ("1.1.1.1", 13335, "Cloudflare"),
            ("8.8.8.8", 15169, "Google"),
            ("2606:4700:4700::1111", 13335, "Cloudflare"),
            ("2001:4860:4860::8888", 15169, "Google"),
            ("::ffff:8.8.8.8", 15169, "Google"),
        ] {
            let network = at(address).network.unwrap();
            assert_eq!(network.number, number, "{address}");
            assert!(network.name.starts_with(name), "{address}: {}", network.name);
        }
    }

    #[test]
    fn knows_countries() {
        let turkey = at("193.140.0.1").country.unwrap(); // The Turkish academic network.
        assert_eq!((turkey.code(), turkey.name(Language::English)), ("TR", "Türkiye"));
        assert_eq!(at("8.8.8.8").country.unwrap().code(), "US");
    }

    #[test]
    fn local_addresses_have_no_place() {
        for address in
            ["10.1.2.3", "192.168.1.1", "100.100.0.1", "224.0.0.251", "fe80::1", "fd00::1", "ff02::fb"]
        {
            assert!(is_local(address.parse().unwrap()), "{address}");
            assert_eq!(at(address), Place::default());
        }
        assert!(!is_local("100.128.0.1".parse().unwrap()));
    }
}
