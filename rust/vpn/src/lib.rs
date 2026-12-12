//! GFN Flow's VPN. `GFNFlowVpn.exe` is a Windows service: it alone has the rights to manage
//! WireGuard tunnels and to read the saved profiles. The app talks to it over a named pipe and
//! shares the profile lists, report checks and route helpers below.

pub mod net;
pub mod profiles;
pub mod report;
pub mod servers;
pub mod service;
pub mod tunnel;
pub mod worker;

use gfn_core::{Error, Result};

/// What the user sees for a failure that has no message of its own.
pub const FAILED: &str = "The VPN service could not complete the request.";

/// Hide the details of a system error behind the general message.
pub(crate) fn plain<T, E>(result: std::result::Result<T, E>) -> Result<T> {
    result.map_err(|_| Error::msg(FAILED))
}

pub(crate) fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}
