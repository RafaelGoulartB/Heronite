//! Where an extension may send requests: the hosts of its manifest, checked
//! on every address the script builds (and on every redirect), and the rate
//! the host keeps for it ([`heronite_package::net`], shared by every kind of
//! extension); and the client that connects to public addresses only
//! ([`public_client`]).

use std::sync::OnceLock;

use heronite_metadata::Http;

pub use heronite_package::net::*;

/// The client of every request a script sends: it connects only to public
/// addresses ([`heronite_images::public`]), the ones it resolved and
/// checked, never through a proxy. A name that leads elsewhere fails with
/// [`heronite_images::public::NotPublic`].
pub fn public_client() -> &'static Http {
    static CLIENT: OnceLock<Http> = OnceLock::new();
    CLIENT.get_or_init(|| Http::default().public_only())
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn a_name_that_leads_home_is_refused() {
        let e = public_client().get("https://localhost/").timeout(Duration::from_secs(5)).send().unwrap_err();
        assert!(e.downcast_ref::<heronite_images::public::NotPublic>().is_some(), "{e:#}");
        for ip in ["10.0.0.1", "192.168.1.2", "172.16.0.1", "169.254.1.1", "100.64.0.1", "0.0.0.0", "::1", "fd00::1", "fe80::1"] {
            assert!(!heronite_images::public::is_public(ip.parse().unwrap()), "{ip}");
        }
        assert!(heronite_images::public::is_public("93.184.216.34".parse().unwrap()));
    }
}
