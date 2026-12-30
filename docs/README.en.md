<p align="center"><img src="../assets/gfn-flow.png" alt="" width="96" height="96"></p>
<h1 align="center">GFN Flow</h1>

<p align="center">
  <strong>Per-game macros and logins, one key away.</strong><br>
  A GeForce NOW desktop utility for Windows
</p>

<p align="center">
  <a href="https://github.com/Mangom72/GFN_Flow/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/Mangom72/GFN_Flow?style=flat-square&color=b9b2ef"></a>
  <a href="https://github.com/Mangom72/GFN_Flow/actions/workflows/windows.yml"><img alt="Windows checks" src="https://github.com/Mangom72/GFN_Flow/actions/workflows/windows.yml/badge.svg"></a>
  <a href="../LICENSE"><img alt="MIT license" src="https://img.shields.io/badge/license-MIT-8cc8aa?style=flat-square"></a>
</p>

<p align="center">
  <a href="https://github.com/Mangom72/GFN_Flow/releases/latest"><strong>Download</strong></a>
  · <a href="INSTALL.en.md">Install</a>
  · <a href="#quick-start">Quick start</a>
  · <a href="#troubleshooting">Troubleshooting</a>
  · <a href="../README.md">한국어</a>
</p>

<p align="center">
  <img src="images/studio.png" alt="The Macro Studio library with login and normal macros grouped by game" width="860">
</p>

<p align="center"><sub>App screens with sample data, taken in an earlier version, so details may differ slightly. The screenshots use the Korean interface; English is available in Settings. A fresh install has no saved games, accounts, or macros.</sub></p>

Playing through GeForce NOW (GFN) often means repeating the same sign-in and menu steps every session. GFN Flow recognizes the GFN game you are running and shows only the macros you made for it. Record or edit a macro, then press **F9** in the game to run or stop it.

## Features

| Feature | What it does |
| --- | --- |
| **Game macros** | Record or edit key presses, clicks, drags, wheel ticks, and waits; play them back only in the matching game. |
| **Input replacements** | In GFN, make a key or mouse side button act as another key, key combination or mouse button. |
| **First-F9 login** | The first F9 after a game starts runs that game's login macro once. |
| **Multiple accounts** | Reuse one login macro with different accounts. An account picker appears only when there are two or more. |
| **Visual workflows** | When a chosen image appears on the game screen, click it, press a key, or run a macro. |
| **Anti-AFK** | Moves the mouse slightly at intervals so GFN does not disconnect you for inactivity. |
| **VPN profiles** | Save WireGuard profiles by provider and country and toggle the active one with F10. |
| **Discord status** | Show the game you are playing on Discord instead of GeForce NOW, or choose which game to show. |
| **Cloud save** | Sign in with Google to keep macros, workflows, settings and game passwords in your Google Drive and use them on other PCs. [Details](CLOUD.en.md) |
| **Game detection** | Review detected games and send the ones you never want detected to the blacklist. |

Hover or select any ⓘ in Settings for a short explanation of how that option works. The interface comes in English and Korean, in three widget sizes.

## Requirements

- **Windows 10 or 11 (x64)**. No separate runtime is needed.
- The GeForce NOW app. For VPN profiles, also install [WireGuard for Windows](https://www.wireguard.com/install/).

## Install

1. Download the ZIP from the [latest release](https://github.com/Mangom72/GFN_Flow/releases/latest) and extract it. Select **Unblock** in the ZIP file's **Properties** first to avoid the Windows download warning.
2. Open PowerShell in the extracted folder and run:

   ```powershell
   powershell -ExecutionPolicy Bypass -File .\Install-Windows.ps1 -StartOnSignIn
   ```

3. Open **GFN Flow** from Start.

See the [installation guide](INSTALL.en.md) for the VPN service and verifying the download.

## Quick start

<img src="images/picker.png" alt="The F9 popup for a detected game, with a Record a macro for this game button under the macro list" width="320" align="right">

1. Start a game in GeForce NOW and press **F9**. A popup lists that game's macros.
2. Select **Record a macro for this game**. A new macro named after the game is created, and a small notice in the top-right corner shows that recording is armed.
3. Click the game window so it is in front, then press **F9** to start recording. Perform the actions and press **F9** again to finish.
4. Review the recorded actions in the editor that opens and select **Save macro**.
5. From now on, press **F9** in the game and choose the macro to run it. Press **F9** during playback to stop.

A recording lasts up to five minutes or 1,000 actions, and stops if you leave the game window. To add actions by hand, open **Macro Studio → New macro → Actions** and use **Add action**.

<br clear="right">

## Usage

### When F9 opens the popup

Choose in **Settings → F9 behavior → Open the picker**.

| Option | F9 opens the popup |
| --- | --- |
| Always | In any app |
| When GeForce NOW is running | While the GFN launcher or a game is open, even in the background |
| When GeForce NOW is focused | Only while a GFN window is selected |
| When a GFN game is running | While a GFN game is detected, even in the background |

Turn off **Run login macro on first F9** to make F9 always open the list. Turn on **Reopen picker after normal macros** to choose the next macro right after one finishes. To decide for one macro, choose **Open the window** or **Do not open the window** under **Window after it runs** in its settings. If a macro fails, the window always opens to show why.

### Login macros and multiple accounts

Use the **Enter saved account** and **Enter saved password** actions for sign-in instead of **Type text**. Account IDs and passwords go to the system credential store, not the macro file.

To add another account for the same game, open the login macro and choose **Settings → Account and password → Manage login accounts → Add profile**. Profiles share the macro's actions and keep separate credentials. With two or more accounts, both the first-F9 login and manual runs ask which account to use.

<p align="center">
  <img src="images/accounts.png" alt="Account picker shown for a login macro with two profiles" width="360">
</p>

### Visual workflows

When something appears on the game screen at an unpredictable time, such as a button, a workflow clicks it, presses a key, or runs a macro for you. Create one in Macro Studio's **Visual Workflows** tab.

1. Select **New workflow**. While the button to wait for is on the game screen, select **Capture the game**. The picture is taken after 3 seconds.
2. Drag over the part to wait for and select **Use this part**. **Try finding it** checks that it is found in the game, without sending input.
3. Choose what to do when it appears. A new step starts with **Click the found image**.
4. Select **Save and start**. <kbd>F9</kbd> pauses it.

Steps run from top to bottom. If the image does not appear in time, the workflow stops or goes on to the next step. **Start by itself when this game opens** starts it once each time you open the game. Matching runs locally; screen images are never uploaded.

### Anti-AFK

GFN disconnects after about eight idle minutes. Turn on the anti-AFK button in the F9 popup's toolbar to move the mouse slightly at intervals (every five minutes). It waits while you are playing. **Settings → Anti-AFK → Where anti-AFK works** sets how far it may go. **Always** switches to GFN for about a second even when it is behind other windows or on another virtual desktop, then switches back. **Only on the desktop you are using** only switches to GFN on the desktop you are using. **Only while GFN is in front** never switches. The widget follows you to whichever desktop you are on.

### VPN (optional)

Import a single-server WireGuard `.conf` from **NordVPN, Proton VPN Free or Plus, Mullvad, or Surfshark**. In **Settings → VPN**, choose a provider and country, select **Import .conf**, then **Use profile** to assign it to F10. Only GFN routes use the VPN; the default internet route stays in place.

<details>
<summary><strong>VPN settings and installation requirements</strong></summary>

<p align="center">
  <img src="images/vpn.png" alt="VPN provider, country, and active profile settings" width="390">
</p>

WireGuard and the GFN Flow VPN service need administrator access only for the first installation. Profile changes and F10 then run as a regular user. **Connect VPN after restart** connects the selected profile when Windows starts, before the app opens. See [VPN setup](INSTALL.en.md#vpn-optional).

</details>

### Discord status

Turn on **Settings → Discord → Show the game on Discord** to put the game you play in GFN on the first line of your Discord status. It is off by default. Turn off Discord under the connections in GeForce NOW's own settings, or both GeForce NOW and the game appear.

If you run another game inside a GFN game, select the controller button at the bottom of the F9 popup and search for that game by name or ID. The choice is remembered for each GFN game, and you can also choose **Do not show**. Turn on **Use the chosen name in the F9 popup** to show the chosen name in the F9 popup title as well.

Under **Show as**, **As the game** shows games on Discord's list with their own ID and icon, with nothing to set up. **Through your own Discord app** shows every game through an application you create in the [Discord developer portal](https://discord.com/developers/applications), and can also show names that are not on the list. It never needs a token or client secret.

### Game detection and the blacklist

GFN Flow remembers each game it detects so you can choose it for macros. In **Settings → Game detection**, use **Delete detected game** to move a game you never want detected to the blacklist, and restore it from there later. Its macros are kept.

### Shortcuts

| Default key | Action |
| --- | --- |
| <kbd>F9</kbd> | Open the macro list / start and finish recording / stop playback |
| <kbd>F10</kbd> | Connect or disconnect the selected VPN |
| <kbd>F12</kbd> | Toggle Windows Mobile Hotspot while a GFN window is in front |
| <kbd>Ctrl</kbd> + <kbd>1</kbd>–<kbd>3</kbd> | Switch Studio tabs (Library, History, Visual Workflows) |
| <kbd>Ctrl</kbd> + <kbd>N</kbd> / <kbd>S</kbd> / <kbd>F</kbd> | New macro / save / search |
| <kbd>Esc</kbd> | Go back |

Change F9, F10, F12 and the anti-AFK toggle in **Settings → Shortcuts** to any F1–F12 key or mouse side button, with optional Ctrl, Alt, or Shift. Every shortcut except F9 can be cleared to leave it unassigned. The back side button shows as `Mouse4` and the forward one as `Mouse5`; one used as an app shortcut no longer goes back or forward in other apps (for the hotspot, only in GFN windows).

Each macro can have its own key too. In Macro Studio, open a macro's settings, select **Shortcut** and press a key or mouse side button: it then runs that macro while its game is the focused GFN window. Keys must differ within one game but may repeat across games, and app shortcuts from Settings cannot be used.

### Input replacements

Under **Settings → Input replacements**, select **Add a replacement**, then set the input to replace on the left and what it becomes on the right. You can replace one key or a mouse side button; it can become a key, a combination such as `Ctrl+C`, or a mouse button. It stays pressed for as long as you hold it.

It works only while a GFN game is in front, and you can limit it to one game. With **Open the window afterwards** on, the F9 popup opens when you release the input. Nothing is replaced while a macro runs or records, and an app shortcut, or a macro shortcut of that game, on the same input goes first.

### Other tools

Less frequent tools sit in the **⋮ (More tools)** menu of the F9 popup toolbar. **Calibrate login** re-records the login click positions while the game is open (<kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>Space</kbd> records, F9 cancels). **Force restart GeForce NOW…** closes and reopens GFN after a confirmation.

<details>
<summary><strong>See the Studio tabs in motion</strong></summary>

<p align="center">
  <img src="images/tabs.gif" alt="Studio tab labels and pages animate together as the active tab changes" width="860">
</p>

Turn off **Page animations** for instant switching. [View the editor screenshot](images/editor.png).

</details>

## Privacy and security

- Account IDs and passwords are stored in Windows Credential Manager. A saved password is never shown in the editor again.
- Macro exports omit account names, extra account profiles, and passwords. **Type text** actions are exported as written, so put sign-in details in the saved-credential actions.
- The recording notice masks letter keys in its last-action line. Recorded input stays in memory until you save.
- **Show the game on Discord** makes the game you play visible to others in your Discord status. It is passed only to the Discord app on this PC. The game list is downloaded from discord.com once a week. To match Korean game titles with their English names, GFN's game list is also downloaded from nvidia.com.
- **Cloud save** keeps macros, settings and game passwords in the hidden app folder of your own Google Drive once you sign in. Nothing is uploaded without signing in. [Details](CLOUD.en.md#security)
- VPN `.conf` files contain private keys. Do not post them in public repositories or issues.

## Troubleshooting

<details>
<summary><strong>F9 does not open the popup</strong></summary>

Check **Settings → F9 behavior → Open the picker**. With "When a GFN game is running", the popup opens only after a game is detected. If you changed the key, check **Settings → Shortcuts**. Blacklisted games are not detected.
</details>

<details>
<summary><strong>Recording does not start when I press F9</strong></summary>

The macro's game window must be in front. If another window is active, Macro Studio reopens with a hint instead of recording. Click the game window once, then press F9.
</details>

<details>
<summary><strong>A login macro clicks in the wrong place</strong></summary>

Positions can shift when the game resolution or window size changes. With the game open, re-record them with **⋮ → Calibrate login**. For your own macros, check the reference resolution under **Advanced settings** in the editor.
</details>

<details>
<summary><strong>I cannot switch VPN profiles</strong></summary>

The active profile cannot change while connected. Disconnect with F10 first, then select **Use profile**.
</details>

If the problem persists, open an [issue](https://github.com/Mangom72/GFN_Flow/issues) with the symptoms, your Windows version, and the app version. Make sure logs and screenshots show no account details or VPN keys.

## Development

GFN Flow is written in Rust with egui. The source is in `rust`.

| Folder | Contents |
| --- | --- |
| `core` | Settings, macro library, game detection, playback, image matching |
| `windows` | Input, shortcuts, tray, widgets, credentials |
| `vpn` | VPN profiles, server comparison, the `GFNFlowVpn` service |
| `app` | The interface and overall behavior |

```powershell
.\rust\cargo.ps1 test
.\rust\cargo.ps1 build --release
```

[`rust/cargo.ps1`](../rust/cargo.ps1) lists the tools you need. `.\tools\Build-Release.ps1 -Version x.y.z` builds the release ZIP. The earlier Python version and its Linux support remain in the history up to [commit 3cfc532](https://github.com/Mangom72/GFN_Flow/tree/3cfc5320eeb8e6639d87b39205c36c24a5b875e4).

Bug reports and suggestions are welcome in [issues](https://github.com/Mangom72/GFN_Flow/issues).

## License

Released under the [MIT license](../LICENSE). See [third-party notices](../THIRD_PARTY_NOTICES.md) for bundled fonts and components. GFN Flow is a personal project and is not affiliated with NVIDIA.
