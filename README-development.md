# Macro Studio

A native GTK macro app for GeForce NOW on Hyprland: a searchable library,
visual action editor, game-specific playback, and run history. Open **Macro
Studio** in the application launcher or run `macro-studio`. F9 and the gamepad
bar icon open its compact game picker. The grid icon opens the full library.

## GeForce NOW utilities

The circular-arrow icon in the main picker's **Utilities** row opens **Force
restart GeForce NOW**. A confirmation popup warns that the current GFN session
will close and unsaved game progress may be lost. Cancel receives initial focus;
Escape, F9, outside dismissal, closing the widget or Guide cancels. Only choosing
**Force restart** enables or validates the existing Japan VPN, then stops the
`com.nvidia.geforcenow` Flatpak and relaunches it. If VPN preparation fails, GFN
is left running and restart is cancelled. This is an idempotent connection action,
not the F10 toggle; an already active VPN is kept connected. If preparation exceeds
120 seconds, restart returns without closing GFN while preparation finishes.
The helper inherits the shared VPN lock, blocking other managed VPN actions
until it exits; it is not killed mid-activation and never restarts GFN later.
The widget itself is not restarted. A successful restart leaves the widget hidden
so GFN keeps keyboard focus. If GFN is already closed, it simply opens.

Restart is unavailable during recording, armed/queued input, playback or a VPN
server test. Repeated confirmations are ignored; a runtime lock prevents
concurrent restarts. Failure to stop GFN never launches a second instance.
Restart shares the VPN action lock, preventing F10/server-test/automatic
disconnect races during the operation. VPN preparation refreshes the managed
control/library routes without attaching a session monitor to the old game or
an unrelated foreground window. After GFN starts, a detached helper safely
replaces only the verified same-user VPN monitor, waits up to 15 seconds for the
new native GFN window, and attaches session monitoring there. Eligible 10-second
auto-off after game detection is retained; a manual disconnect during the wait
is respected. An existing NordVPN CLI connection must report Country: Japan
before restart can proceed. Game profiles, credentials and macro data are retained.

## Keyboard and gamepad

Opening the widget takes exclusive layer keyboard focus, allowing it to receive
clicks even when a fullscreen GFN game has captured the mouse. Hiding it releases
focus normally; Macro Studio never switches workspaces or warps the pointer.
First-F9 automatic Login behavior is unchanged.

- **↑ / ↓**, **Home / End**: select a compact-list macro; **Enter**: run it.
- **← / →**: collapse / expand a focused category. **Tab / Shift+Tab**: controls.
- **Escape**: back in Settings/Library; dismiss on the main picker.
- **Ctrl+L**: Library, **Ctrl+,**: Settings from the picker.
- Library retains **Ctrl+F** search, **Ctrl+N** create and **Ctrl+S** save.
- Controller **Guide/Home** opens or closes the widget without automatic login.
  **D-pad / left stick** navigates, **A/south** selects, **B/east** goes back,
  **LB / RB** moves to the previous / next control. Button positions follow Xbox
  conventions; PlayStation uses Cross/Circle and L1/R1.

Controllers reconnect automatically using the existing `python-libevdev`
dependency and user input-device permissions. Only udev-identified gamepads are
read; no keyboard/mouse device is opened by this controller service. Navigation
requires the widget or its own GTK menu to hold focus. A controller is grabbed
only after it returns to neutral, and released after held buttons/stick directions
are released on dismissal. UI input stays inside GTK, with no virtual input
injection. Guide while hidden is observed without grabbing, so another program
may also handle that button. On systems without readable gamepads, keyboard and
mouse controls continue working.

## App settings

Use the settings icon in either interface, or `macro-studio settings`. Settings
stay inside the same widget. Back or Escape returns to the page you were editing;
outside dismissal remembers Settings too. Reopening from the bar or F9 resumes
the dismissed page. Close (×), or the bar button while visible, resets navigation.

Choose **English** or **한국어**, toggle **Page animations**, or select a
**Compact / Standard / Large** widget size. Preferences save immediately to
`~/.config/auto-macro/settings.json`. Language changes update UI labels, hints,
and the bar tooltip without changing macro names, games, passwords or draft
values. Page animation settings affect native page transitions and control
feedback; popup opening follows your compositor’s animation settings.

Mouse-wheel gestures over inputs never change a dropdown, number, or text field.
They scroll the containing page instead. Dropdown lists still open normally;
clicking options, typing, keyboard editing, and spin-button clicks still work.

### Find a Japan VPN server

On Windows with the GFN Flow VPN service installed, open **Settings → VPN**.
Choose a provider and the country for the WireGuard file, then select
**Import .conf**. You can save one profile per provider and country. Select
**Use profile** to make it the profile used by F10 and **Force restart**.
The country menu accepts country names and two-letter codes.
Disconnect with F10 before switching profiles. If your existing NordVPN Japan
profile was migrated, it stays selected until you change it.

Get a single-server Windows configuration with its private key from
[NordVPN](https://support.nordvpn.com/hc/en-us/articles/51470867535633),
[Proton VPN](https://protonvpn.com/support/wireguard-configurations) (including
Free where available), [Mullvad](https://mullvad.net/en/help/wireguard-app-windows),
or [Surfshark](https://support.surfshark.com/hc/en-us/articles/6586553044498).
Choose a server available to your account. The country in GFN Flow labels the
profile; the downloaded file determines which server is used. ExpressVPN's
Windows manual setup uses OpenVPN and is not available in this WireGuard picker.

The Windows service stores imported keys in a protected local directory.
It builds the GFN routes itself and leaves the default internet route in place.
The NordVPN Japan server comparison remains available while that profile is
selected.

Use the search icon (**Find best JP server**) in **Settings → Japan VPN** on
Linux or **Settings → VPN** on Windows.
The same button cancels a running test. Testing is allowed during a game, with
a nonblocking warning that latency may increase or the game may be interrupted.
Recording and macro playback still block testing. The scan serializes VPN changes
with the widget and F10. Progress and measured results stay in Settings, including
when the popup is dismissed and reopened.
Server rows show their IP and description, such as `93.118.43.10 · Current`
(the configured server at test start) or `93.118.43.11 · Tokyo`.
The full hostname remains available in the tooltip.
If a new test fails, the retained table is labeled **Previous results** with its
measurement time so it cannot be mistaken for the failed attempt.

Hover the main widget's VPN icon for a fresh GFN latency measurement. The tooltip
updates asynchronously using three TCP handshakes to `66.22.144.44:443` over the
current route, including when VPN is off. This is connection latency rather than
streaming/UDP ping. Moving away, hiding the widget, or clicking cancels the check;
each new hover checks again. Measurements never change routes or block VPN toggles.
Standalone VPN status widgets are hidden; VPN state stays on the existing icon.

The scan gets NordVPN recommendations around Tokyo and Osaka, tests up to two
servers per city plus the current server, and ranks eight TCP connection
attempts per server by failure rate, then median latency plus variation. It also
shows a **Without VPN** result, measured through sockets bound to the physical
network interface without disconnecting the VPN. These
probes reach the existing GFN connection/control endpoint (`66.22.144.44:443`);
they do not measure streaming bandwidth or UDP packet loss. Your current split
VPN routes `66.22.144.0/24` and the managed catalog host addresses described
below; the game stream keeps its existing route.

A temporary NetworkManager profile is created atomically with its own interface,
autoconnect disabled and only the test host route. Its isolation is verified
before activation. It preserves the existing VPN connection and normal internet route, and is deleted after
testing or cancellation. The winner is saved to the existing `gfn-jp` profile
for the **next VPN connection**, without changing the current active connection.
Failed tests keep the previous server; failed persistence restores its peer.
Cleanup preserves the VPN state from before testing: an existing split VPN stays
connected (or is restored if lost), while a previously disconnected VPN stays off.
Results and timestamp live in private `~/.local/state/auto-macro/vpn-servers.json`.
Private credentials remain in NetworkManager and the original WireGuard config;
reports contain only public server metadata and measurements.

When **Without VPN** has zero failed attempts and strictly lower median latency
than every tested VPN server, and wins the latency/variation ranking, the existing GFN session monitor restores the
**10-second disconnect countdown after game detection**. This applies only to
the managed `gfn-jp` split VPN. A matching network and result no older than 24
hours are required. Missing/failed/slower/tied direct results keep the VPN on.
Game/window changes, a new comparison, or VPN disconnect/reconnect cancel the
countdown. The existing status widget shows the timer. The launcher has no
10-minute timeout; manual connect/disconnect controls remain available.

### GFN Library over the split VPN

The installed login helper resolves `apps.gxn.nvidia.com` and the native
client's observed control hosts (`prod`, `ap-japan`, and `ap-india` under
`cloudmatchbeta.nvidiagrid.net`) before each split VPN connection. Current
control DNS answers can fall outside the original `66.22.144.0/24` subnet.
Exact public IPv4 `/32` routes cover catalog and launch-control traffic in
addition to that legacy subnet. No default route or broad streaming subnet is
added. A shared destination IP carries any other traffic to that IP as well.

NetworkManager stores these addresses in the existing nonsecret
`user.data[auto-macro.gfn-library-routes]` metadata (maximum 64 host routes).
DNS failure leaves the profile unchanged. Active refresh retains older managed
addresses for the client's cached connections; a cold VPN connection prunes
them to current DNS answers. Saved and active profiles are validated against
their own metadata, with rollback on failure. The live peer endpoint and private
key are preserved. Reconnect the VPN to refresh DNS changes during a session.

Latency hover and server testing resolve a current production-control address
rather than probing the previously fixed `66.22.144.44` address, which timed out
during diagnosis. Each measurement or scan
keeps one address fixed for route checks, TCP probes, and its saved report.
Temporary server-test profiles route only that test address with a lower route
metric so they win over the live tunnel's matching `/32`, and retain the
existing isolation, cleanup and VPN-state preservation behavior. These remain
TCP connection measurements rather than in-game UDP latency measurements.

## Remembered games

Every detected GFN game is saved in the private library’s `games` catalog,
including games without macros. It remains in the game dropdown after the
session closes or Macro Studio restarts. Names come from the game title with
GeForce NOW branding removed. **Super Raft Boat Classic** is displayed and saved
as **Salsa Now**, while matching its real title.

Existing game labels and generated login names migrate to the full game names
(Honkai: Star Rail, Zenless Zone Zero, Wuthering Waves and Neverness to Everness).
Custom macro names, actions and original profile/keyring references are retained.
Game names can change without rearming an already-attempted first-F9 login.
Game metadata is included in export/import; older files without it still work.
Discovering a game does not create or run any macro.

## Manage your macros

List rows show only the **game name** and **action count**. Login/Normal appears
once in each section header. Original macro names remain available on hover and
in the editor; search still matches them. No per-row First F9 label is shown.


Top-level navigation uses Library (list) and History (clock) icons with tooltips. **New macro** or
**Edit** opens a contextual editor. One header Back arrow handles all navigation:
recording setup → Actions, editor/History/Import/Export → Library, Library → main.
Returning to the main game picker resets Macro Manager navigation to Library.
Temporary outside-click or F9 dismissal resumes the current page when reopened
with either F9 or the bar button.

1. In the library, use **New macro** to add a Login macro or Normal macro.
2. In **Settings**, enter a name and choose a known game from the dropdown.
   Its saved detection rule is filled automatically. For **Custom game…**, enter
   a game name and choose **Window title contains** for plain text, or
   **Advanced title pattern** for a case-insensitive regular expression.
   Choose **Login** or **Normal** using the Macro type selector, including when
   editing an existing macro. Both the library and quick picker have separate,
   collapsible **Login Macros** and **Normal Macros** sections. Search expands
   matching library groups temporarily; clearing search restores their state.
   **Account and password** lets you change the account and enter a new masked
   password. Account edits and passwords use Secret Service, never the macro
   file. Leave the password blank to keep the saved password; it is never loaded
   into the editor. Changing credentials preserves original profiles and any
   duplicates still using the previous credentials.
3. In **Actions**, choose an action from the dropdown. Wait uses a millisecond
   spinner; Click uses X/Y spinners with reference-resolution validation; Press
   key uses a searchable key dropdown and Ctrl/Alt/Shift/Super checkboxes; Type
   text uses a multiline field. Saved-account/password actions need no argument
   and use the keyring. Use **+** to append an action. Select any row to edit it
   through the same form; changes update the draft immediately. Use the clear
   icon beside “Edit action” to start a new action, arrows to reorder, and minus
   to remove. Invalid input shows a message and blocks Add/Save. Short windows
   scroll the input form while keeping action controls and Save available.
4. Use **Save**. Select a library row to reveal edit, duplicate, hide/show,
   delete, restore, or queue it using the familiar icon controls. Every icon
   has a tooltip and accessible name.

For another account in the same game, open the game's login macro and use
**Settings → Account and password → Manage login accounts → Add profile**. Give the account a name
you can recognize in the picker. F9 and manual runs ask which profile to use
only when that macro has more than one. The profiles share the macro's actions;
account IDs and passwords stay in the system credential store, and the extra
profiles are omitted from exports.

**Hide** excludes a macro from the picker and automatic login. Show hidden
macros using the library's filter, then use the eye control to show one again.
**Delete** moves the macro to app trash; use the Deleted macros filter and undo
icon to restore it. Deleted imports are not silently reimported. Original GFN
profiles and their keyring entries are preserved.

The four existing login macros are imported as references. They continue using
the original account, coordinates, and timing behavior until edited. Saving
an edit creates an independent library macro and preserves the source profile.
New/edited actions use the exact delays shown in the editor. Login-only action
count sets the cutoff for standard Login playback; Full login plays the entire
sequence. Set 0 to run all actions. Normal macros always run manually and play
all actions. Changing type preserves the actions (including credential actions
from a former login), turns automatic execution off when changing to Normal,
and does not automatically re-enable it when changing back to Login.

## Play and stop

- First F9 in a focused recognized game runs its enabled first-F9 login once.
  Successful Login Macros leave the widget hidden; press F9 again to open the list.
  Failed actions still reopen it with an error.
  Later F9 presses open/close the picker. A hidden/deleted/disabled macro cannot
  auto-run. Normal macros never trigger automatic login, regardless of name.
  Only one automatic login can be selected per named game.
- Select a macro's play icon in the library to **queue it for F9**. Focus the
  matching game yourself and press F9. Queuing never sends input immediately.
  The picker also provides play buttons for its matching game.
- A small click-through widget shows elapsed time, completion percentage and
  compact counters: `↻ 2/5` current repeat, `# 3/12` current action, and
  `Σ 14/60` completed actions across all repeats. Current action/name appear
  below. It stays for three seconds after completion, cancellation or failure,
  with a result icon and frozen elapsed time; the stop hint disappears then.
  Starting another macro replaces the result immediately. Typed text and
  credential values are never shown. Placement matches the recording widget.
- F9 during playback stops it. The bar icon becomes a stop icon; clicking it
  stops playback too. Hover shows the current macro/action progress.
- Clicking outside the popup hides it while retaining the current page,
  editor draft, subpage and scroll state. F9 reopens that page. F9 can also
  dismiss the visible popup without resetting it; first-F9 login and queued
  input actions retain their existing priority.
- **×** resets navigation to the main picker. The bar button toggles the
  popup and resets navigation too. Dropdown/menu clicks remain inside the
  popup interaction, including menu surfaces beyond the main rectangle.
  Outside clicks pass through to their target application. The focused app
  and pointer are never moved to implement dismissal.
- Repeat count, action delay, and repeat delay belong to each macro. Login
  macros configured for first-F9 playback must have one repeat.
- Playback requires the selected game to remain focused, including during
  waits. The editor/picker hide during input. No workspace or window-focus
  switching is performed by the player. Library, editor/settings, history, and
  import/export stay inside the same widget. Keyboard focus is on-demand when
  you click into the widget; playback releases that focus before sending input.
  There is no separate manager window or file dialog.
- The popup follows the macro bar icon on its monitor, with an 8px gap, and
  stays within the usable screen area. F9 uses the focused monitor's icon.
  Picker, Library and Editor keep the same anchor. Bottom/vertical bars,
  scaled monitors and missing icon geometry have bounded fallback placement.
- The popup uses a restrained native Hyprland opening/closing animation;
  in-widget navigation uses 160ms transitions, with 100ms hover feedback.
  GTK transitions respect `gtk-enable-animations`; popup motion follows
  Hyprland's animation setting. Input playback/recording still hides the
  surface immediately, without waiting for decorative animation.
- History keeps the last 100 completion/failure/cancellation results and
  durations, without storing account text, passwords, or action payloads.

For a click action, use the crosshair icon to **capture a click position**.
Set the game's title pattern first, hide the editor with that control, move your
pointer to the desired point in the game, then press F9. The point is mapped to
the macro's reference resolution and added to the editor; no click is sent.
Save to keep it. This captures one position without recording input.

## Record a macro

In **Editor → Actions**, use the record-circle icon. Choose keyboard and/or
mouse recording, then choose whether to replace or append actions. **Arm
recording**, focus the matching game yourself, and press **F9** to start.
Press **F9** again or click the bar's stop icon to finish. Leaving the game,
device errors, five minutes, or the 1,000-action limit also stop capture.
Recording F9 presses do not run or consume the game's first-F9 login.
Escape stays a normal game input during capture; it does not stop recording.
In recording setup, Escape/Back cancels arming and returns to Actions. Close,
Library/History, a new editor, or changing the editor's game Settings also cancels
arming. Outside dismissal preserves it; reopen with the bar/Guide to see the
same controls and use **Cancel recording** to change options.

A focus/device/limit stop leaves your draft ready without opening over another
app. The bar shows a review icon; the next F9/bar/Guide opens the draft before
any automatic login. An explicit F9/bar/Guide stop opens review immediately.
F10 VPN and F12 hotspot shortcuts pause while recording is armed, recording, or
playback is active; anti-AFK skips its nudges during the same period. Existing
connection/anti-AFK preferences are retained. Manual controls outside Macro
Studio remain independent.

Recorded key presses/releases, holds, click positions, drags, wheel ticks and
waits return to the same editor draft. The action delay becomes 0 ms to retain
recorded timing. Appending converts the existing per-action delay into explicit
waits, preserving the timing and Login cutoff of the previous actions. Review or edit the actions, then **Save**. The undo icon beside
Record discards the latest take and restores the previous draft actions.
An empty recording leaves existing actions unchanged. Mouse recording is for
menus and visible pointers, not games that lock the pointer for camera control.

Capture starts only after the explicit F9 start, reads physical input devices
without grabbing them, and keeps events in memory until Save. Typed keys are
recorded: use the existing saved-account/password actions for login credentials.
F9, F10 and F12 are excluded. No raw input log or action payload is written to
status/history. Playback releases its held keys/buttons when stopped or when
the game loses focus. Recording uses the already installed `python-libevdev`
and readable `/dev/input/event*` devices; it does not need a new daemon/package.

While recording, a small click-through HUD appears in the game monitor's top
right corner, below reserved desktop bars. It shows elapsed time, recorded action
count and the F9 stop shortcut, with the latest captured action on a compact
second line. Mouse actions and navigation/modifier keys are described directly;
letter/number/punctuation keys and arbitrary text are masked to avoid exposing
typed credentials. The last action stays visible while idle and is never written
to shared status/history. It never takes keyboard focus or adds an input listener.
Existing F9/bar/gamepad Stop behavior is
unchanged. The HUD disappears when recording ends, including focus/device errors
and action/time limits; a new take starts at zero. English/Korean follows Settings.

## Visual workflows

The **Visual Workflows** tab in Macro Studio adds ordered screen conditions to
the existing macro system. It does not identify games: it uses the game/title
rules and live sessions already recognized by the application. Automation is
off until explicitly enabled for a workflow; only one workflow per game can be
selected for automatic startup.

A workflow can wait for an image, wait for a duration, or execute an action
unconditionally. Each step has an ordered action list: fixed or detected-image
clicks (with offsets), key combinations, waits, and existing Login/Normal macros.
Macro actions wait for actual playback completion before the next action or
image condition. Macro selections use saved IDs, so renaming a macro does not
break the reference. Deleted, disabled, or wrong-game macros fail validation
rather than sending input to another game.

To configure **Start Game → Login → Next Button**:

1. Create a workflow and choose a game from the existing game list. Set its
   reference resolution to the resolution used for your reference images.
2. Add an image step for Start Game. Import or capture/crop its reference image,
   optionally limit the search region, and add a fixed-coordinate or
   detected-image click action.
3. Add a second image step for Login and choose the game's existing Login macro
   as its action. Playback completion is awaited automatically.
4. Add a third image step for the next button and its click action. Save the
   workflow and enable automatic startup for that game.
5. Use the recognition-only test to tune regions, confidence and repeated-match
   confirmation before running. Testing never executes the step's actions.

Coordinates and search regions are game-relative at the workflow's reference
resolution, not desktop coordinates. Captures are restricted to the recognized
game window; matching normalizes the centered reference-aspect content to the
reference resolution, using the same letterbox convention as existing clicks.
Keep crops distinctive and search regions small for better speed and fewer false
matches. Changed UI scale, aspect ratio, animations, overlays or game artwork may
require new reference images and thresholds. Matching is local; no screen images
are uploaded to a service.

Automatic startup waits for the recognized game to be focused and never focuses
an unrelated application. Each live game session gets at most one automatic run,
including failed or stopped runs; use Start for an explicit rerun. While a visual
workflow owns the session, F9 opens/toggles the existing panel instead of starting
a second login. Opening its controls through F9 or the manager pauses the workflow;
resume explicitly when ready. With visual automation disabled, original first-F9
login behavior is unchanged. Use the workflow controls to pause, resume or stop.
Pause before opening another window; other focus loss stops automation safely.
Return to the game when resuming. Existing input commands already underway, particularly
legacy login waits, retain their original cancellation latency.

Matching is throttled between samples and runs outside the GTK thread. Large
search/FFT areas are rejected with a request to choose a smaller search region;
in particular, a full 4K screen needs a restricted region. Confidence is normalized
RGB similarity, not a statistical probability or OCR confidence.

The new capture/matcher uses the locally installed `grim`, Pillow and NumPy.
Missing capture or imaging tools produce an error when the feature is used;
ordinary macros do not require image matching. Live GFN capture, fractional-DPI
behavior, game UI scaling and actual injected input still require verification
on the target desktop.

## Files and compatibility

- Library: `~/.config/auto-macro/library.json` (versioned, atomic writes, private
  permissions, previous revision in `library.json.bak`). Schema version 2 stores
  explicit `login` and `normal` types. Version 1 `sequence` entries (including
  trash) migrate to `normal`; stored `login` entries retain their type and
  first-F9 settings. Names are never used to infer types. The original version 1
  file is retained as private `library.v1.bak`; old exports can still be imported.
- History: `~/.config/auto-macro/history.json`.
- Visual workflows: `~/.config/auto-macro/workflows.json`, reference images in
  the adjacent `visual-images/` directory, and automatic-run claims in
  `workflow-sessions.json`. These use the library's private atomic-write
  convention without changing the existing macro library schema. Keep the
  workflow file and its images together when backing up or moving them.
- Playback status for the bar: `~/.local/state/auto-macro/playback.json`.
- Bar icon geometry: `~/.local/state/auto-macro/anchor-<monitor>.json`, written
  atomically by the bar only when its position changes. No macro data is stored.
- Outside-click integration: `popup_click.lua`, loaded by the user Hyprland
  keybinds file. Three non-consuming mouse observers run a dismissal request
  only while this popup is mapped and the click is outside it. They do not
  read input devices, record keys, grab focus, or launch the service on a
  stale click. Normal clicks and modifier bindings remain available.
- Session attempts: `~/.local/state/auto-macro/sessions.json`.
- Import/export in the **More** menu uses the library format; `macros.example.json` is an
  importable Normal macro example. Exports exclude account names and account
  keyring references, and passwords stay in the keyring. Imports have first-F9 auto login turned off.
- Existing account names in older independent macros remain readable for
  compatibility; saving an edit moves that account into the keyring. Previously
  stored passwords and original profiles remain unchanged. Keyring references
  are shared by duplicates until edited; credential changes create fresh entries
  so either copy can be edited independently. Trash/restore preserves references.
- Original profiles are resolved into independent action definitions when
  exported. Provide an account and keyring credential on the destination before
  using imported login macros.

Game detection reuses the installed GFN title matcher and adds each library
macro's game/title rule. Arbitrary browser pages are excluded. F10 toggles Japan VPN;
Anti-AFK remains available through its widget control. F9 macro control, F12
hotspot, and existing Ctrl+Alt shortcuts remain available. Connection and
calibration controls are always visible in the picker’s bottom icon bar. One VPN
button switches between Connect and Disconnect according to the current status;
active tools are highlighted. Unknown states disable the affected control.
Status is checked in the background every three seconds while the popup is
visible, using bounded, read-only checks. The information icon opens status and
shortcut help; warnings use a warning icon. VPN stays connected unless manually
disconnected or a verified faster direct connection enables the 10-second
post-game-detection countdown described above. The 10-minute no-game timeout
remains disabled.

The early `macros.json` command-list prototype is superseded by the structured
library. No configured command-list file existed on this machine during the
migration. This version authors input sequences and login macros; it does not
record global keyboard/mouse streams, add schedules, or run arbitrary scripts.
See [RESEARCH.md](RESEARCH.md) for the macro apps and patterns reviewed.

## Run and verify

```sh
macro-studio                        # full library/editor
python3 auto_macro.py show          # picker only, no auto-login
macro-studio settings               # in-widget preferences
macro-studio vpn-toggle             # same as F10, connects or disconnects VPN
python3 auto_macro.py f9            # same as F9; starts/stops armed recording or playback
python3 auto_macro.py hide
systemctl --user status auto-macro.service
journalctl --user -u auto-macro.service
python3 -m unittest discover -s tests -v
python3 -m compileall -q auto_macro.py detection.py macro_library.py macro_engine.py macro_manager.py visual_integration.py visual_workflows.py visual_images.py ui_visual_workflows.py tool_status.py vpn_servers.py ui_vpn.py tests
python3 auto_macro.py preview --width 430
python3 auto_macro.py preview-manager --width 920
python3 auto_macro.py preview-editor --width 360
python3 auto_macro.py preview-widget --width 430
python3 ui_qa.py                    # 142 state/size previews, temporary fixture data
```

Previews use GTK offscreen windows. The watcher scans every 500ms and refreshes
before F9; a complete session restart between polls with identical address/game
cannot be distinguished. Original login waits retain the existing worker's
behavior and may take up to its next action to respond to cancellation. New
sequences check cancellation/focus every 100ms during waits and between short
text bursts. An individual input command already in progress finishes before
the next check. No actual GFN gameplay/login test has been performed yet.

Uses the already installed Python, PyGObject, GTK3, gtk-layer-shell, Hyprland,
NetworkManager/libNM, ydotool, python-libevdev, Linux input headers, Secret Service, and GFN login system. No packages
added. The desktop entry, service, F9 client, and bar widget reference this
project path; update them if moving it. Backups are in
`~/.local/state/auto-macro/backups/manager-v1/`.

The redesigned UI and all macro status surfaces share `ui_tokens.json` and
`ui_theme.py`. See [UI_DESIGN.md](UI_DESIGN.md) for layout, state, accessibility,
and rendering checks. Redesign backups are in
`~/.local/state/auto-macro/backups/ui-redesign/`.
