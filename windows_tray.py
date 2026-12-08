"""Tray right-click menu as a native Windows popup menu.

GTK3's Gtk.Menu opened from a Gtk.StatusIcon misbehaves on Windows: it stays open after a click
elsewhere (GTK issue 360) and can open on the wrong monitor. A Win32 menu shown with
TrackPopupMenuEx closes on any outside click or Esc, opens at the pointer on its monitor and
looks like every other tray menu. The menu returns the chosen command, which then runs on the GTK
main loop after the menu is gone.
"""
import ctypes as c
from ctypes import wintypes as w
from dataclasses import dataclass
from typing import Callable

MF_STRING, MF_GRAYED, MF_CHECKED, MF_SEPARATOR = 0x0, 0x1, 0x8, 0x800
TPM_RIGHTBUTTON, TPM_RIGHTALIGN, TPM_BOTTOMALIGN = 0x2, 0x8, 0x20
TPM_NONOTIFY, TPM_RETURNCMD = 0x80, 0x100
SM_MENUDROPALIGNMENT = 40
WS_POPUP = 0x80000000
WM_NULL = 0


@dataclass
class Item:
    label: str
    action: Callable
    shortcut: str = ''
    checked: bool = False
    enabled: bool = True
    default: bool = False


def menu_items(picker, gfn_windows, afk=None):
    """What the menu shows now; None is a separator. gfn_windows: whether a GFN window exists;
    afk: whether anti-AFK runs (the popup's tool status is stale while the popup is hidden)."""
    tr = picker.tr
    shown = picker.window.get_visible() and not (picker.busy or picker.recorder)
    afk = picker.tool_status.get('afk') if afk is None else afk
    vpn = picker.tool_status.get('vpn')
    # Opening this menu takes focus, which hides the popup before the item runs; so the
    # item does what its label said when the menu opened instead of toggling again.
    if picker.busy or picker.recorder:
        first = picker.toggle  # Shows the running macro's Stop bar.
    elif shown:
        first = picker.close
    else:
        first = lambda: picker.open(auto=False)
    return [
        Item(tr('Hide GFN Flow' if shown else 'Open GFN Flow'), first,
             picker.shortcut_name('picker'), default=True),
        Item(tr('Macro Studio'), picker.manage),
        Item(tr('Settings'), picker.tray_settings),
        None,
        Item(tr('Anti-AFK'), picker.afk_action, picker.shortcut_name('afk'), checked=afk is True,
             enabled=afk is not None and (afk is True or gfn_windows) and not picker.busy),
        Item(tr('VPN'), picker.vpn_action, picker.shortcut_name('vpn'), checked=vpn is True,
             enabled=vpn is not None and not picker.busy and not picker.vpn_testing),
        Item(tr('Mobile Hotspot'), picker.hotspot_action, picker.shortcut_name('hotspot'),
             enabled=not picker.busy),
        None,
        Item(tr('Exit'), picker.shutdown),
    ]


class Native:
    """The few user32 calls the menu needs, kept apart so tests can replace them."""

    def __init__(self):
        user = self.user = c.WinDLL('user32', use_last_error=True)
        user.CreatePopupMenu.restype = w.HMENU
        user.AppendMenuW.argtypes = [w.HMENU, w.UINT, c.c_size_t, w.LPCWSTR]
        user.SetMenuDefaultItem.argtypes = [w.HMENU, w.UINT, w.UINT]
        user.TrackPopupMenuEx.argtypes = [w.HMENU, w.UINT, c.c_int, c.c_int, w.HWND, c.c_void_p]
        user.TrackPopupMenuEx.restype = c.c_int
        user.DestroyMenu.argtypes = [w.HMENU]
        user.CreateWindowExW.restype = w.HWND
        user.CreateWindowExW.argtypes = [w.DWORD, w.LPCWSTR, w.LPCWSTR, w.DWORD, c.c_int, c.c_int,
                                         c.c_int, c.c_int, w.HWND, w.HMENU, w.HINSTANCE, c.c_void_p]
        user.SetForegroundWindow.argtypes = [w.HWND]
        user.PostMessageW.argtypes = [w.HWND, w.UINT, w.WPARAM, w.LPARAM]
        self.owner = None

    def owner_window(self):
        # A hidden window of our own: the menu needs a foreground owner to close on outside clicks.
        if not self.owner:
            self.owner = self.user.CreateWindowExW(0, 'STATIC', 'GFN Flow tray', WS_POPUP,
                                                   0, 0, 0, 0, None, None, None, None)
        return self.owner

    def show(self, entries):
        """Show [(label or None, flags, default)] at the pointer; the chosen 1-based index or 0."""
        user = self.user
        menu = user.CreatePopupMenu()
        if not menu:
            return 0
        try:
            for index, (label, flags, default) in enumerate(entries, 1):
                if label is None:
                    user.AppendMenuW(menu, MF_SEPARATOR, 0, None)
                    continue
                user.AppendMenuW(menu, MF_STRING | flags, index, label)
                if default:
                    user.SetMenuDefaultItem(menu, index, 0)
            point = w.POINT()
            user.GetCursorPos(c.byref(point))
            owner = self.owner_window()
            user.SetForegroundWindow(owner)
            align = TPM_RIGHTALIGN if user.GetSystemMetrics(SM_MENUDROPALIGNMENT) else 0
            chosen = user.TrackPopupMenuEx(menu, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON
                                           | TPM_BOTTOMALIGN | align, point.x, point.y, owner, None)
            user.PostMessageW(owner, WM_NULL, 0, 0)  # Lets the next tray click open the menu again.
            return chosen
        finally:
            user.DestroyMenu(menu)


_native = None


def entries(items):
    rows = []
    for item in items:
        if item is None:
            rows.append((None, 0, False))
            continue
        label = f'{item.label}\t{item.shortcut}' if item.shortcut else item.label
        flags = (0 if item.enabled else MF_GRAYED) | (MF_CHECKED if item.checked else 0)
        rows.append((label.replace('&', '&&'), flags, item.default))
    return rows


def popup(picker, native=None):
    """Show the tray menu and run the chosen item once the menu has closed."""
    global _native
    from windows_input import all_windows
    from windows_tools import afk_active
    try:
        gfn_windows = bool(all_windows(include_minimized=True))
    except OSError:
        gfn_windows = False
    items = menu_items(picker, gfn_windows, afk_active())
    if native is None:
        _native = _native or Native()
        native = _native
    chosen = native.show(entries(items))
    item = items[chosen - 1] if 0 < chosen <= len(items) else None
    if item is not None and item.enabled:
        picker.GLib.idle_add(lambda: (item.action(), False)[1])
    return item
