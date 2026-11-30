# Macro app patterns reviewed

Reviewed the projects' own feature pages and documentation on 2026-10-15.

| App | Useful patterns | Applied here |
| --- | --- | --- |
| [Pulover's Macro Creator](https://www.macrocreator.com/features/) | Visual command editing, mouse/keyboard actions, waits and repeat/loop controls | Editable action list, step builder, reorder/remove, timing and repeats |
| [AutoKey](https://github.com/autokey/autokey) / [API docs](https://autokey.github.io/api.html) | Organized reusable phrases/scripts, window-specific automation, keyboard/text actions | Searchable game library, reusable sequences, title rules, explicit enable/hide state |
| [CrossMacro](https://github.com/alper-han/CrossMacro/) | Macro files, visual editing, cancellation, repeat settings, window rules, coordinate capture, execution feedback | Import/export, queue-for-F9, cancellable player, game guards, one-point capture, progress and history |

The app now puts the macro library and editor at the center. VPN/anti-AFK are
secondary tools. Existing GFN logins seed the library, rather than defining the
entire application's capabilities. Familiar icons handle standard actions;
tooltips and accessible names explain them, while ambiguous choices keep text.

AutoKey targets X11, and Pulover's Macro Creator targets Windows. CrossMacro
offers a much broader automation stack and Wayland support, but adopting its
full runtime would add another application/backend and require integrating the
existing GFN detection and keyring workflow. No third-party app was installed.
The installed GTK/Hyprland/ydotool tools already fit this bounded implementation.

Global recording, screen/image conditions, scheduling, and arbitrary scripting
are not implemented in this version. Single-position capture and explicit
action editing provide authoring without adding an always-listening recorder.
