//! GFNFlowVpn.exe. Without arguments it runs as the installed service. The service starts itself
//! again as `worker <operation>` for each request, so one that hangs or crashes can be stopped.
#![allow(non_snake_case)]

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [] => gfn_vpn::service::run(),
        ["worker", operation] => gfn_vpn::worker::main(operation),
        // The installers check that the program starts on this PC before they switch to it.
        ["check"] => {
            println!("GFNFlowVpn {}", env!("CARGO_PKG_VERSION"));
            0
        }
        _ => {
            eprintln!("GFNFlowVpn runs as a Windows service. Use Install-Windows-Vpn.ps1.");
            2
        }
    };
    std::process::exit(code);
}
