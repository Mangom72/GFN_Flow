//! Utilities beside macros: anti-AFK, VPN, Mobile Hotspot and restarting GeForce NOW.

pub mod afk;
pub mod cloud;
pub mod discord;
pub mod hotspot;
pub mod restart;
pub mod vpn;
pub mod vpn_servers;
pub mod dialog;

/// Format seconds as MM:SS, and H:MM:SS from one hour on (anti-AFK runs for hours).
pub fn elapsed_text(seconds: u64) -> String {
    let (hours, rest) = (seconds / 3600, seconds % 3600);
    if hours > 0 {
        format!("{hours}:{:02}:{:02}", rest / 60, rest % 60)
    } else {
        format!("{:02}:{:02}", seconds / 60, seconds % 60)
    }
}

#[cfg(test)]
mod tests {
    use super::elapsed_text;

    #[test]
    fn clock() {
        assert_eq!(elapsed_text(0), "00:00");
        assert_eq!(elapsed_text(61), "01:01");
        assert_eq!(elapsed_text(3599), "59:59");
        assert_eq!(elapsed_text(3600 + 62), "1:01:02");
    }
}
