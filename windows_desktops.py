"""Windows virtual desktops through documented APIs only.

IVirtualDesktopManager tells which desktop a window is on and moves this process's own
windows (the HUDs and the popup) to the current desktop. Explorer keeps the desktop order and
the current desktop in the registry. Switching uses the system shortcut Win+Ctrl+Left/Right,
because Windows offers no public call to change the current desktop.
"""
import ctypes as c
from ctypes import wintypes as w
import uuid
import winreg

from windows_input import emit, keyboard_packet

KEY = r'Software\Microsoft\Windows\CurrentVersion\Explorer\VirtualDesktops'
CLSID_MANAGER = 'aa509086-5ca9-4c25-8f95-589d3c07b48a'
IID_MANAGER = 'a5cd92ff-29be-454c-8d04-d82879fb3f1b'
VK_CONTROL, VK_LWIN, VK_LEFT, VK_RIGHT = 0x11, 0x5b, 0x25, 0x27
KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP = 0x1, 0x2


class GUID(c.Structure):
    _fields_ = [('data1', w.DWORD), ('data2', w.WORD), ('data3', w.WORD), ('data4', w.BYTE * 8)]

    @classmethod
    def of(cls, value):
        return cls.from_buffer_copy((value if isinstance(value, uuid.UUID) else uuid.UUID(value)).bytes_le)

    def uuid(self):
        return uuid.UUID(bytes_le=bytes(self))


class Manager:
    def __init__(self):
        ole = c.OleDLL('ole32')
        c.windll.ole32.CoInitializeEx(None, 0x2)  # Apartment; already initialized by GTK is fine.
        self.pointer = c.c_void_p()
        ole.CoCreateInstance(c.byref(GUID.of(CLSID_MANAGER)), None, 0x17,
                             c.byref(GUID.of(IID_MANAGER)), c.byref(self.pointer))
        table = c.cast(c.cast(self.pointer, c.POINTER(c.c_void_p))[0], c.POINTER(c.c_void_p))
        self._on_current = c.WINFUNCTYPE(c.HRESULT, c.c_void_p, w.HWND, c.POINTER(w.BOOL))(table[3])
        self._desktop_id = c.WINFUNCTYPE(c.HRESULT, c.c_void_p, w.HWND, c.POINTER(GUID))(table[4])
        self._move = c.WINFUNCTYPE(c.HRESULT, c.c_void_p, w.HWND, c.POINTER(GUID))(table[5])

    def on_current(self, hwnd):
        result = w.BOOL()
        self._on_current(self.pointer, hwnd, c.byref(result))
        return bool(result.value)

    def desktop_of(self, hwnd):
        result = GUID()
        self._desktop_id(self.pointer, hwnd, c.byref(result))
        value = result.uuid()
        return None if value.int == 0 else value

    def move(self, hwnd, desktop):
        self._move(self.pointer, hwnd, c.byref(GUID.of(desktop)))


_manager = None


def manager():
    """The COM object, or None where virtual desktops are unavailable."""
    global _manager
    if _manager is None:
        try:
            _manager = Manager()
        except OSError:
            _manager = False
    return _manager or None


def desktop_ids():
    try:
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER, KEY) as key:
            data = bytes(winreg.QueryValueEx(key, 'VirtualDesktopIDs')[0])
    except OSError:
        return []
    return [uuid.UUID(bytes_le=data[index:index + 16]) for index in range(0, len(data) - 15, 16)]


def current_desktop():
    try:
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER, KEY) as key:
            return uuid.UUID(bytes_le=bytes(winreg.QueryValueEx(key, 'CurrentVirtualDesktop')[0]))
    except (OSError, ValueError):
        return None


def on_current(hwnd):
    """True when hwnd is on the desktop being shown, or when that cannot be told."""
    current = manager()
    try:
        return current is None or current.on_current(hwnd)
    except OSError:
        return True


def desktop_of(hwnd):
    current = manager()
    try:
        return current.desktop_of(hwnd) if current else None
    except OSError:
        return None


def distance_to(desktop):
    """Desktops to move right (positive) or left (negative) to show desktop; None if unknown."""
    order, here = desktop_ids(), current_desktop()
    if desktop is None or desktop not in order or here not in order:
        return None
    return order.index(desktop) - order.index(here)


def switch_by(steps):
    """Press Win+Ctrl+Right/Left once per desktop, as the user would."""
    arrow = VK_RIGHT if steps > 0 else VK_LEFT
    packets = [keyboard_packet(0, 0, VK_CONTROL), keyboard_packet(0, KEYEVENTF_EXTENDEDKEY, VK_LWIN)]
    for _ in range(abs(steps)):
        packets += [keyboard_packet(0, KEYEVENTF_EXTENDEDKEY, arrow),
                    keyboard_packet(0, KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP, arrow)]
    packets += [keyboard_packet(0, KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP, VK_LWIN),
                keyboard_packet(0, KEYEVENTF_KEYUP, VK_CONTROL)]
    emit(*packets)


_pythonapi_ready = False


def handle(gtk_window):
    """HWND of a realized GTK window, or None."""
    global _pythonapi_ready
    surface = gtk_window.get_window() if gtk_window is not None else None
    if surface is None:
        return None
    if not _pythonapi_ready:
        c.pythonapi.PyCapsule_GetPointer.restype = c.c_void_p
        c.pythonapi.PyCapsule_GetPointer.argtypes = [c.py_object, c.c_char_p]
        gdk = c.CDLL('libgdk-3-0.dll')
        gdk.gdk_win32_window_get_handle.restype = c.c_void_p
        gdk.gdk_win32_window_get_handle.argtypes = [c.c_void_p]
        handle.gdk = gdk
        _pythonapi_ready = True
    pointer = c.pythonapi.PyCapsule_GetPointer(surface.__gpointer__, None)
    return handle.gdk.gdk_win32_window_get_handle(pointer) or None


def keep_on_current(gtk_window):
    """Bring one of our own windows to the desktop being shown (HUDs follow the user)."""
    try:
        hwnd = handle(gtk_window)
        current = manager()
        if not hwnd or current is None or current.on_current(hwnd):
            return False
        here = current_desktop()
        if here is None:
            return False
        current.move(hwnd, here)
        return True
    except (OSError, AttributeError, ValueError):
        return False
