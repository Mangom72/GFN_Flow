# Install GFN Flow

[README](README.en.md) · [한국어](INSTALL.md) · [Latest download](https://github.com/Mangom72/GFN_Flow/releases/latest)

GFN Flow runs on Windows 10 and 11 (x64). Releases up to 0.3.0 are the earlier Python version, and 0.3.0 is the last one for Linux.

## Install

1. Download the ZIP from the latest release and extract it. Select **Unblock** in the ZIP file's **Properties** first to avoid the Windows download warning. The programs are not code-signed yet.
2. Open regular PowerShell in the extracted folder and run:

   ```powershell
   powershell -ExecutionPolicy Bypass -File .\Install-Windows.ps1
   ```

3. Open **GFN Flow** from Start.

Add `-StartOnSignIn` to start GFN Flow when you sign in, or `-Launch` to open the Studio after installation.

Run the same command to update. It replaces an installed Python version and keeps your macros, settings, and accounts. The MSYS2 runtime you installed for that version is no longer used.

If the app crashes, the cause is written to `%LOCALAPPDATA%\MacroStudioNative\crash.log`.

## Install from source

1. Install [Rust](https://rustup.rs/) with the `stable-x86_64-pc-windows-gnu` toolchain.
2. Extract the MinGW-w64 build from [WinLibs](https://winlibs.com/) to `%USERPROFILE%\dev\winlibs`. To keep it elsewhere, set the environment variable `GFN_MINGW` to its `bin` folder.
3. Run the same install command in the repository folder. It builds the app and installs it.

## VPN (optional)

1. Install [WireGuard for Windows](https://www.wireguard.com/install/).
2. Open PowerShell as administrator under the Windows account that will use GFN Flow. Run this from the extracted folder, or from the repository folder if you installed from source:

   ```powershell
   powershell -ExecutionPolicy Bypass -File .\Install-Windows-Vpn.ps1
   ```

3. Download a single-server WireGuard configuration from [NordVPN](https://support.nordvpn.com/hc/en-us/articles/51470867535633), [Proton VPN Free or Plus](https://protonvpn.com/support/wireguard-configurations), [Mullvad](https://mullvad.net/en/help/wireguard-app-windows), or [Surfshark](https://support.surfshark.com/hc/en-us/articles/6586553044498).
4. In **Settings → VPN**, select the provider and country that match the file, import it, and choose **Use profile** to assign it to F10.

Run the same command to update the service. Your profiles and settings are kept, and a connected VPN stays connected.

Enable **Connect VPN after restart** to connect the selected profile when Windows starts. It is off by default. Disconnecting with F10 leaves the VPN off until you reconnect it or restart Windows.

For a NordVPN Japan profile, enable **Compare VPN servers at startup** to connect to the best VPN server from a startup test. If the test fails or GeForce NOW is already running, the current server is used.

Disconnect before changing the active profile. Available servers depend on your provider and plan. Keep the WireGuard configuration private because it contains a private key.

## Verify the download

Compare the archive hash with the `.sha256` file from the same release. Use the file name for the version you downloaded.

```powershell
Get-FileHash -Algorithm SHA256 .\GFN_Flow-x.y.z.zip
```
