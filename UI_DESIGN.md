# Macro Studio UI redesign

## Changed files

- `auto_macro.py`: picker rows, focus handoff, shared theme integration.
- `macro_manager.py`: library/editor/history/files layout and interaction states.
- `ui_theme.py`, `ui_tokens.json`, `assets/filter.svg`: shared design system.
- `tests/test_ui.py`, `ui_qa.py`: regression checks and native render fixtures.
- `README.md`, `UI_DESIGN.md`: usage/design/verification documentation.
- `~/.config/quickshell/end4-pC/modules/ii/bar/GfnAntiAfk.qml`: macro launcher/stop widget.
- `~/.config/quickshell/end4-pC/modules/ii/bar/PcHotspotBuffs.qml`: GFN status branch.
- `~/.local/share/gfn-autologin-linux/gfn_widget.py`: GFN status theme/accessibility.

The app is native GTK3 with a Quickshell bar integration. There is no HTML/JS
frontend. `auto_macro.py` owns the single layer window and picker, while
`macro_manager.py` builds the embedded library/editor/history/files views.
Gtk signals drive the existing library model, draft fields, filters, and
selection. Persistence and macro execution remain in `macro_library.py` and
`macro_engine.py`.

## Structure and hierarchy

```
Compact title / back / close
Library | History                  Files menu
Search                                  Filter
Visible macros                  More   + New macro

Login Macros ▾ count
    Game name
    Action count
Normal Macros ▾ count
    Game name
    Action count

Selected macro actions only
Count / temporary result or validation message
```

The library uses a grouped GTK tree with compact disclosure icons, replacing
native depth indentation. Login/Normal headers have identical text/count/icon
alignment, including when empty, and collapse with one click or keyboard
navigation (Left/Right, Space/Enter). Empty groups contain a muted, non-selectable
“No macros to show.” row, so they remain collapsible. Group headers cannot select a macro or
expose edit/delete actions. Search reveals matching groups without changing
their saved in-memory expansion state. The quick picker uses the same type
labels with GTK expanders and maintains one selection across both sections.
Shared category/macro markup and padding align both interfaces at the same
20px inset; system-theme list margins/padding are neutralized only in macro
lists. Macro rows use 6px vertical padding, down from 10px.

Both views give their remaining vertical space to a scrolled macro list.
Context/count and always-visible tool controls live in a footer outside that
scroll area. The compact view requests 520px and Library 600px; the layer window
uses an explicit size request so GTK cannot collapse it to its content minimum.
The height is bounded by the monitor workarea, Hyprland reserved desktop bars,
top anchor, and bottom margin. Showing context actions reduces
the list viewport instead of increasing page height. Offscreen fixtures accept
explicit width/height pairs.

The main list shows the game name once as the primary line and only the action
count underneath. Type appears once in the section header; original macro names
and exceptional disabled/hidden/deleted state remain available in tooltips.
Per-row login suffixes and First F9 labels are absent. New macro is the one primary
creation control. Import/export is a secondary menu. The selection toolbar is
absent until a row is selected; trash views only offer Restore, and Delete uses
the danger color. Hover does not change selection.

The editor retains Settings and Actions. Settings includes an explicit type
selector and an Account and password section. Password entries stay masked and
empty on load; a blank password preserves its reference. Credential edits use
fresh keyring entries so original profiles and duplicates remain independent.
Normal macros hide first-F9/cutoff controls while preserving their manual actions. Settings uses two columns at 640px and
above, then stacks identity/credentials/playback at smaller widths. Numeric
fields share a compact two-column grid. Game selection reuses known game rules;
custom games offer literal title matching or an explicit advanced regex mode.
Action fields use numeric waits/coordinates, a searchable Linux-key dropdown
with modifier checkboxes, multiline text, or a no-argument explanation. Keys
come from the same definitions used by validation. Untouched imported strings
and key-event order are preserved. Invalid action input disables Add/Save and
keeps the current editor available for correction/removal. Reference validation
reads typed values immediately, with errors visible in Settings as well. The
input inspector scrolls independently in short windows; action controls and
macro Save remain outside it. Multiline text is shortened to one display row,
while its complete payload stays in the form and saved action. Actions display numbered, readable
instructions. Selecting a row loads a structured form; valid edits update that
row in the draft and Save persists the macro. Add appends the form as a new row;
clear selection starts a fresh form. Action dropdown labels are human readable,
while the file/engine retain the existing action IDs and strings. Add/capture stay available,
while reorder/remove appear for the selected step. The save footer is separated
by a thin rule and is only available when a draft exists.

History uses the same name-plus-metadata row hierarchy. Files stays inside the
widget with a path entry and an explicit transfer action. The quick game picker
also uses selectable rows and reveals Run/Full login for the selected macro.
The bar icon and both GFN status implementations share the palette.

## Visual system

`ui_tokens.json` is the common source for GTK and QML: neutral near-black base,
slightly lighter surfaces, distinct hover/selection shades, pale violet accent,
muted secondary text, and restrained red for dangerous/error states. No gradients
or decorative cards. `ui_theme.py` generates GTK styles and legacy status styles.

- Font is Pretendard Variable. Body is 13px, title 16px, macro name 14px, and metadata 11px.
- Spacing: 4 / 8 / 12 / 16px; wide settings columns use 24px.
- Icons: 16px app controls, 22px bar icon.
- Buttons: approximately 30px; transparent by default, filled for primary action.
- Row: approximately 48px for a name and metadata line.
- Borders: 1px structural rules, no repeated framed containers.

The direction draws on [Linear's hierarchy/density redesign](https://linear.app/changelog/2024-03-20-new-linear-ui)
and [Raycast's contextual action pattern](https://manual.raycast.com/action-panel),
with a layout specific to game macros and the anchored widget.

## Accessibility and verification

Search/list/menu navigation uses GTK keyboard behavior. Added Ctrl+F search,
Ctrl+N new sequence, Ctrl+S save, Escape back/clear selection/close, and Delete
for the selected library macro. Delete never intercepts text editing in Search.
Icons retain accessible names/tooltips; long names have tooltips. Text contrast
is tested against base, surface, and selected colors at 4.5:1 or higher.

All views remain in the same layer window. Keyboard focus is on-demand after
clicking into the widget. Before injected input, the layer releases keyboard
focus, hides, and synchronizes with the display. No window/workspace switching
or pointer warping is performed for UI inspection.

`python3 ui_qa.py` generates 142 actual GTK offscreen previews at 360/430/920px:
library, selected/hover, action editor, settings, history, files, empty search,
long names, expanded/collapsed type groups, Login/Normal settings, account editing, game picker, and status controls. Fixture data is temporary and uses
dummy account text. Additional dense-list renders at 360×420, 430×520 and
920×640 inspect the top and bottom of both scroll views. Geometry tests verify
that the final macro is reachable, footers stay at the bottom, collapsed groups
do not shrink the window, and compact/Library text aligns. Structured-input
renders cover key/modifiers, coordinates, multiline text, invalid values and
custom game rules at 360/430/920px, including 360x420 form scrolling. Tests cover
legacy action round trips, untouched shortcut order, selected-row editing after
reorder, invalid-value recovery, literal title escaping and pre-focus-out numeric
saves. Structured inputs live in macro_inputs.py; macro_engine.py plays authored
and recorded actions while preserving the version 2 file schema. Live library, quick picker, and bar are also inspected on
the desktop. GFN gameplay/input still needs a live game to verify.

## Motion and popup placement

The GTK layer is centered under the bar's macro icon, separated by 8px, and
clamped to the monitor's logical work area with a 12px screen inset. The bar
publishes its monitor-local icon rectangle when it changes. Bar clicks supply
`--screen`; F9 selects the focused monitor. A missing/invalid anchor falls back
to the usable top-right corner. Both views use the same placement function in
`ui_popup.py`; taller Library/Editor pages retain the compact picker's origin.
Reserved bars are counted once. Bottom/vertical bars, display scaling and
rotations use the same geometry rules.

`ui_motion.py` uses native GtkStack transitions for picker/library and recording
setup, plus short frame-clock transitions for notebook pages. Studio tabs
slide in from the direction of travel and fade to full opacity; editor tabs
fade in. Durations are shared tokens (160ms pages, 100ms hover).
Rapid navigation resets the outgoing page;
GTK's animation setting disables content motion. Offscreen previews stay
static. The dedicated `macro-studio-popup` Hyprland layer rule in
`~/.config/hypr/custom/rules.lua` uses `popin 97%` for the main popup; the
compositor controls opening/closing and removes input immediately on hide.
The existing bar tooltip retains its native shell animation, with short
hover/press feedback on the macro icon. Popup corners share the 8px token.

Native frame captures in `ui-previews/motion/` check opening and closing, in
addition to static desktop/narrow renders. No foreground-window change or
pointer movement is needed for verification.


## Contextual editing

Library and History are the only top-level tabs. New/Edit opens a dedicated
editor view in the same widget, with Settings/Actions tabs and Back to Library.
Import/Export also uses a contextual view. Navigation uses the existing native
stack transitions; Ctrl+S targets the editor only, while Escape/Ctrl+F return to
Library. The compact header orders Manage macros before Close, keeping × at
the far right, including when queued-action controls are present.

## Dismiss and resume

Outside clicks and F9 use temporary hide. Reopening with F9 restores the same
picker/manager view and its existing widgets, retaining draft fields, nested
pages, filters, selections and scroll. The hidden bar toggle resumes that page
too. Close (×) and the bar toggle while visible reset navigation to the picker;
the bar's active-playback/recording Stop behavior is
unchanged. First-F9 login and queued input actions keep their priority.
The manager's Back to game macros button also resets its navigation to Library,
so opening it again from the main picker starts at Library rather than the
previous editor, History or file view.
One header Back arrow replaces the editor, file and recording footer arrows.
Its localized tooltip/accessibility name follows its destination: recording
setup → Actions, editor/files/History → Library, Library → game picker.

`popup_click.lua` observes mouse presses using non-consuming Hyprland bindings,
without focus/input grabs or device access. It dispatches only for a mapped
Macro Studio layer and an outside point. The app checks the current layer
identity, ignores the bar icon's press until Qt emits the toggle, and protects
GTK menus/combobox popup interactions. GTK event observation delegates every
event normally; a recent child-menu press remains protected after its action
unmaps the menu. A stale dismissal event cannot start the daemon.


## Compact tools and icon actions

The tools expander is replaced by an always-visible bottom toolbar: a single
state-aware VPN action, anti-AFK, calibration and status/help. Connected/running
tools use a subtle success-color highlight. Unknown status disables the control;
VPN actions invalidate their cached state until a fresh check. `tool_status.py`
checks both supported VPN providers and the anti-AFK service with two-second
read-only command timeouts. Polling runs off the GTK thread every three seconds
while visible; updates preserve selection and page state.

Library/History navigation, creation, Save, Import/Export, playback and recording
actions use native symbolic icons with accessible names and tooltips. Macro
names, categories and form labels remain visible. Routine instructions live in
information popovers instead of permanent paragraphs. Recording still exposes
its short typed-key warning; validation and command failures remain available.
Picker failures switch the status control to a warning icon and include the
message in its tooltip. No execution, credential or persistence format changed.


## Remembered game names

The game selector includes a persistent catalog in the library’s optional
version-2 `games` list. Each entry contains only a display name and title rule.
The existing detector remains the qualification gate; idle launchers and
unrelated browser windows are excluded. Detected game titles remove GeForce NOW
branding, with Super Raft Boat Classic displayed as Salsa Now. Existing labels
and generated login names migrate while original profile and keyring identities
remain unchanged. Session login claims now use the detection rule, migrating old
name-based claims, so display-name updates do not trigger another automatic login.
Catalog updates do not rebuild an open editor. New editor views read the latest
catalog; existing drafts and selection remain intact. No macro is created merely
because a game was detected.


## Settings, language and input wheel behavior

The gear/tool icon in both headers opens `ui_settings.py` inside Picker.stack.
It preserves the previous picker/Manager view, existing drafts and selection.
Back/Escape returns to that view; temporary dismissal resumes Settings. The
explicit Close/visible-bar reset behavior is preserved; hidden-bar reopen resumes.
Native rows provide
English/Korean, page animations and three bounded widget sizes; no cards or
extra decoration. Settings fit at 360x420, with page scrolling available when
needed. Wider forms cap their row width for readable alignment.

`preferences.py` validates and atomically writes private settings separately
from macro/credential storage. `ui_localization.py` and `ui_ko.json` update marked
UI chrome in place; combo rendering translates display labels without changing
IDs/models, technical keys or game names. User content never goes through UI
translation. `playback.json` publishes only the language alongside existing
status so the Quickshell macro widget follows it. GTK Motion updates existing
stacks and respects the system animation setting; compositor popup animation
remains managed by Hyprland.

`ui_input_scroll.py` guards entries, number fields, dropdowns, text areas and
ranges before their default wheel handlers. Wheel gestures adjust the nearest
page scroll area; text inputs skip their own internal scroll viewport. Values
and draft actions remain untouched. Ordinary page/list scrolling, open-menu
navigation, typing, keyboard controls and explicit spin-button clicks remain.

F10 now runs `macro-studio vpn-toggle`, using fresh bounded VPN status and a
nonblocking per-user lock to ignore repeats during an action. Unknown status
does not guess an action. The existing GFN helper performs connect/disconnect.
Anti-AFK is still an explicit widget tool; F9/F12 keep their existing behavior.


## Reliable language switching

Translation bindings retain their GTK widget wrappers until the widget’s destroy
signal. Weak references alone lost label wrappers while GTK retained the native
widgets, leaving Korean labels frozen when switching back to English. Strong
tracking with explicit cleanup now covers labels, tooltips, accessibility and
redrawn controls without changing user data. Regression checks force garbage
collection and event-loop delays through repeated English/Korean switches, and
verify all bindings are released on destroy. Previews include English restored
after Korean at all three widths.

## Japan VPN server search

Settings includes one Japan VPN section with a search/cancel icon, progress and
a compact results grid. English/Korean labels update in place; tooltips explain
TCP metrics and the scope of the existing control-only split route. It shares
the Settings page scroller, tokens and single header Back. Native previews cover
ready/running/results in both languages at 360/430/920px, plus a direct winner
and a short 360x420 layout (142 total fixtures).

`vpn_servers.py` requests public NordVPN recommendations around Tokyo/Osaka
coordinates and checks returned countries/cities and WireGuard metadata. A
temporary NM clone reuses its existing secret, with a /32 route for the GFN probe
host and no DNS/default-route changes. It ranks connection failures, median TCP
handshake latency and timing variation; it makes no streaming quality claim.
Saved results include public metadata and a timestamp, never private keys.

The original connection stays active. The winner updates its persistent peer for
the next connection; cancellation/failure removes the probe, and a failed save
restores the original peer. All changes serialize with the widget/F10 lock.
Game detection runs before testing, between probes and before saving. Macro
input/recording cannot start during the scan. Ordinary daemon shutdown cancels
and lets the worker clean up; startup/next search removes owned stale probes.
Source review regressions cover intended connect/disconnect actions and late
cancellation before/during persistence.

Each scan now includes a physical-interface-bound Without VPN TCP baseline,
with the same target, sample count and metrics. It never silently substitutes
the tunnel route if direct binding fails. Version 2 reports add explicit
direct/vpn row kinds, direct network identity and the comparison; version 1
reports remain readable but cannot enable automatic disconnect.

The installed `gfn_login.py` monitor owns the restored 10-second countdown after
game detection. Its shared comparison predicate requires a reliable direct
result with lower median latency than every VPN result. The monitor rechecks
the same variation-aware ranking before allowing a disconnect. It also checks
24-hour freshness and physical route identity, the exact game window/title,
comparison timestamp and active VPN connection identity. The countdown cancels
on any change and uses the same VPN lock at expiry. Only the managed split
backend is eligible. The existing widget's countdown_until support displays
the timer, localized using Macro Studio's published language.
