"""Windows session integration for the original GTK window hierarchy."""
from contextlib import contextmanager
from concurrent.futures import Future, TimeoutError
import ctypes as c
from ctypes import wintypes as w
from enum import Enum
from functools import lru_cache
import msvcrt
import os
from pathlib import Path
from queue import Empty, SimpleQueue
import threading
import weakref

CONFIG = Path(os.environ['APPDATA']) / 'MacroStudioNative'
RUNTIME = Path(os.environ['LOCALAPPDATA']) / 'MacroStudioNative' / 'runtime'
STATE = RUNTIME.parent / 'state'


@lru_cache(maxsize=1)
def configure_fonts(root):
    from windows_input import api
    os.environ.setdefault('PANGOCAIRO_BACKEND', 'fc')
    directory = root / 'assets' / 'fonts'
    if directory.is_dir():
        fontconfig = c.WinDLL('libfontconfig-1.dll')
        add_fonts = api(fontconfig, 'FcConfigAppFontAddDir', c.c_int, c.c_void_p, c.c_char_p)
        if not add_fonts(None, str(directory).encode('utf-8')):
            raise RuntimeError('The bundled app fonts could not be loaded.')


@contextmanager
def file_lock(path):
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open('a+b') as handle:
        handle.seek(0)
        try:
            msvcrt.locking(handle.fileno(), msvcrt.LK_NBLCK, 1)
        except OSError:
            raise BlockingIOError('Another operation is running.') from None
        try:
            yield handle
        finally:
            handle.seek(0)
            msvcrt.locking(handle.fileno(), msvcrt.LK_UNLCK, 1)


class Layer:
    """Translate GTK layer-shell calls to ordinary Windows GTK toplevels."""
    Edge = Enum('Edge', 'TOP LEFT RIGHT')
    KeyboardMode = Enum('KeyboardMode', 'NONE EXCLUSIVE')
    Layer = Enum('Layer', 'OVERLAY')
    windows = weakref.WeakKeyDictionary()

    @classmethod
    def init_for_window(cls, window):
        cls.windows[window] = {'monitor': None, 'margins': {}}
        window.set_keep_above(True)
        window.set_skip_taskbar_hint(True)
        window.connect('size-allocate', cls.position)
        window.connect('map', cls.mapped)

    @classmethod
    def mapped(cls, window):
        cls.position(window)
        import windows_desktops
        windows_desktops.keep_on_current(window)  # Open on the desktop the user is looking at.
        if window.get_accept_focus():
            window.present()

    @classmethod
    def position(cls, window, *_):
        item = cls.windows[window]
        monitor = item['monitor'] or window.get_display().get_primary_monitor()
        if monitor is None:
            return
        geometry = monitor.get_geometry()
        margins = item['margins']
        left = margins.get(cls.Edge.LEFT, 0)
        if cls.Edge.RIGHT in margins:
            left = geometry.width - window.get_size()[0] - margins[cls.Edge.RIGHT]
        window.move(geometry.x + left, geometry.y + margins.get(cls.Edge.TOP, 0))

    @classmethod
    def set_monitor(cls, window, monitor):
        cls.windows[window]['monitor'] = monitor

    @classmethod
    def set_margin(cls, window, edge, amount):
        cls.windows[window]['margins'][edge] = amount
        cls.position(window)

    @classmethod
    def set_keyboard_mode(cls, window, mode):
        window.set_accept_focus(mode == cls.KeyboardMode.EXCLUSIVE)
        window.set_focus_on_map(mode == cls.KeyboardMode.EXCLUSIVE)

    @staticmethod
    def set_namespace(*_):
        pass

    set_anchor = set_exclusive_zone = set_layer = set_namespace


CALIBRATION_CHORD = (0x3, 0x20)
WM_REBIND_HOTKEYS = 0x8001


def keyboard_modifiers():
    from windows_input import key_state
    return sum(mask for vk, mask in ((0x12, 1), (0x11, 2), (0x10, 4)) if key_state(vk) & 0x8000) | (
        8 if key_state(0x5b) & 0x8000 or key_state(0x5c) & 0x8000 else 0)


class Hotkeys:
    def __init__(self, picker, actions):
        self.picker, self.actions = picker, actions
        self.ready = threading.Event()
        self.bound = {}
        self.registered = {}
        self.requests = SimpleQueue()
        self.next_id = 1
        self.revision = 0
        self.capturing = False
        self.capture = None  # Who gets captured chords; None means the Settings page.
        self.macro_chords = {}  # {chord: [(title pattern, macro id)]}, swapped whole by the GTK thread
        self.startup_warning = False
        self.hotspot_hook = False
        self.thread_id = None
        self.thread = threading.Thread(target=self.listen, name='macro-hotkeys', daemon=True)
        self.thread.start()
        if not self.ready.wait(3):
            raise RuntimeError('Windows hotkeys did not initialize.')

    def apply(self, shortcuts, save=None, partial=False):
        from preferences import Preferences, shortcut_chord
        if not Preferences.valid('shortcuts', shortcuts):
            raise ValueError('Choose a different shortcut for each action.')
        hotspot = shortcut_chord(shortcuts['hotspot']) if shortcuts['hotspot'] else None
        desired = {shortcut_chord(shortcuts[action]): action for action in ('picker', 'vpn', 'afk')
                   if shortcuts[action]}
        desired[CALIBRATION_CHORD] = 'calibrate'
        added = {}

        def register(chord):
            number = self.next_id
            while number in self.bound or number in added.values():
                number = number % 0xbfff + 1
            self.next_id = number % 0xbfff + 1
            modifiers, key = chord
            return number if self.register(None, number, 0x4000 | modifiers, key) else None

        try:
            if not partial and hotspot is not None and hotspot != getattr(self, 'hotspot_chord', None):
                if not self.hotspot_hook:
                    raise ValueError('The hotspot shortcut listener is unavailable.')
                # The scoped listener does not hold a global registration. Probe for
                # conflicts, except F12, which Win32 reserves for the debugger.
                if hotspot[1] != 0x7b and hotspot not in self.registered:
                    number = register(hotspot)
                    if number is None:
                        raise ValueError('That shortcut is already in use or reserved by Windows.')
                    self.unregister(None, number)
            for chord in desired.keys() - self.registered.keys():
                number = register(chord)
                if number is not None:
                    added[chord] = number
                elif not partial:
                    raise ValueError('That shortcut is already in use or reserved by Windows.')
            if save is not None:
                save()
        except BaseException:
            for number in added.values():
                self.unregister(None, number)
            raise

        for chord in self.registered.keys() - desired.keys():
            self.unregister(None, self.registered[chord])
        available = self.registered | added
        self.registered = {chord: available[chord] for chord in desired if chord in available}
        self.bound = {number: (chord, desired[chord]) for chord, number in self.registered.items()}
        self.hotspot_chord = hotspot
        self.shortcuts = shortcuts.copy()
        self.revision += 1

    def listen(self):
        from preferences import DEFAULT_SHORTCUTS
        from windows_input import api, user, kernel
        from windows_recording import KeyEvent, callback_type, module, next_hook, peek, set_hook, unhook
        self.register = api(user, 'RegisterHotKey', w.BOOL, w.HWND, c.c_int, w.UINT, w.UINT)
        self.unregister = api(user, 'UnregisterHotKey', w.BOOL, w.HWND, c.c_int)
        get_message = api(user, 'GetMessageW', c.c_int, c.POINTER(w.MSG), w.HWND, w.UINT, w.UINT)
        self.thread_id = api(kernel, 'GetCurrentThreadId', w.DWORD)()
        message = w.MSG()
        peek(c.byref(message), None, 0, 0, 0)  # Create the message queue before signalling readiness.
        held = False
        previous_key = None
        swallowed = None

        @callback_type
        def hotspot(code, msg, pointer):
            nonlocal held, previous_key, swallowed
            if code >= 0:
                try:
                    event = KeyEvent.from_address(pointer)
                    if not event.flags & 0x12:
                        down = not event.flags & 0x80
                        if swallowed == event.vk:
                            # The game never saw this key go down, so it must not see it repeat or go up.
                            if not down:
                                swallowed = None
                            return 1
                        target = self.macro_target(event.vk) if down else None
                        if target:
                            swallowed = event.vk
                            self.picker.GLib.idle_add(self.dispatch_macro, *target)
                            return 1
                except Exception:
                    pass
                chord = getattr(self, 'hotspot_chord', None)
                if chord is None:
                    return next_hook(None, code, msg, pointer)
                modifiers, key = chord
                if previous_key != key:
                    previous_key, held = key, False
                event = KeyEvent.from_address(pointer)
                if event.vk == key and not event.flags & 0x12:
                    down = not event.flags & 0x80
                    if down and not held and not self.capturing and keyboard_modifiers() == modifiers:
                        self.picker.GLib.idle_add(self.dispatch, chord, 'hotspot', self.revision, False)
                    held = down
            return next_hook(None, code, msg, pointer)

        hook = None
        try:
            hook = set_hook(13, hotspot, module(None), 0)
            self.hotspot_hook = bool(hook)
            try:
                self.apply(self.picker.preferences.data['shortcuts'])
            except ValueError:
                self.startup_warning = True
                self.apply(DEFAULT_SHORTCUTS, partial=True)
            self.ready.set()
            while get_message(c.byref(message), None, 0, 0) > 0:
                if message.message == 0x0312 and message.wParam in self.bound:
                    self.picker.GLib.idle_add(self.dispatch, *self.bound[message.wParam], self.revision, self.capturing)
                elif message.message == WM_REBIND_HOTKEYS:
                    self.process_changes()
        finally:
            if hook:
                unhook(hook)
            for number in self.bound:
                self.unregister(None, number)

    def macro_target(self, vk):
        """(macro ids, window address) when vk with the held modifiers is a macro key of the
        focused GFN game; otherwise None, and the key goes to the game untouched."""
        entries = self.macro_chords.get((keyboard_modifiers(), vk)) if self.macro_chords else None
        picker = self.picker
        if not entries or self.capturing or picker.busy or picker.recorder or picker.pending_record:
            return None
        from windows_input import active_window
        from detection import login
        window = active_window()
        if not login.is_gfn_session(window):
            return None
        identities = [identity for pattern, identity in entries if pattern.search(window.title)]
        return (identities, window.address) if identities else None

    def dispatch_macro(self, identities, address):
        self.picker.run_shortcut_macro(identities, address)
        return False

    def process_changes(self):
        while True:
            try:
                future, shortcuts = self.requests.get_nowait()
            except Empty:
                return
            if future.set_running_or_notify_cancel():
                try:
                    self.apply(shortcuts, save=lambda: self.picker.preferences.set('shortcuts', shortcuts))
                except Exception as error:
                    future.set_exception(error)
                else:
                    future.set_result(None)

    def dispatch(self, chord, action, revision, was_capturing):
        if revision == self.revision:
            if self.capturing:
                if action != 'hotspot':
                    (self.capture or self.picker.settings_page.capture_chord)(chord)
            elif not was_capturing:
                self.actions[action]()
        return False

    def post(self, message):
        from windows_input import api, user
        return self.thread_id is not None and api(
            user, 'PostThreadMessageW', w.BOOL, w.DWORD, w.UINT, w.WPARAM, w.LPARAM)(self.thread_id, message, 0, 0)

    def change(self, shortcuts):
        request = Future()
        self.requests.put((request, shortcuts.copy()))
        if not self.post(WM_REBIND_HOTKEYS):
            request.cancel()
            raise ValueError('The shortcut listener is unavailable.')
        try:
            request.result(timeout=2)
        except TimeoutError:
            if request.cancel():
                raise ValueError('The shortcut listener is unavailable.') from None
            request.result()
        self.startup_warning = False

    def close(self):
        if self.post(0x0012):
            self.thread.join(1)


def owner_identity(pid):
    from windows_input import api, kernel, open_process, close_handle
    handle = open_process(0x1000, False, pid)
    if not handle:
        return None
    try:
        timestamps = [w.FILETIME() for _ in range(4)]
        get_times = api(kernel, 'GetProcessTimes', w.BOOL, w.HANDLE, *[c.POINTER(w.FILETIME)] * 4)
        if get_times(handle, *(c.byref(value) for value in timestamps)):
            start = timestamps[0]
            return {'pid': pid, 'start': (start.dwHighDateTime << 32) | start.dwLowDateTime}
    finally:
        close_handle(handle)
    return None
