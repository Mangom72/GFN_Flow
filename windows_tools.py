"""GFN restart, calibration and the scoped utility controls on Windows."""
import ctypes as c
from ctypes import wintypes as w
from pathlib import Path
import subprocess
import threading
import time

from detection import login
import windows_desktops as desktops
from input_activity import macro_input_active
from windows_host import RUNTIME, STATE, file_lock
from windows_input import (GFN_EXE, SW_RESTORE, SW_SHOWMINNOACTIVE, active_window, all_windows, api,
                           as_window, bring_to_front, cursor_position, foreground_hwnd, gfn_process_running,
                           input_idle_ms, is_minimized, move_cursor, nudge_mouse, show_window, user)

# GeForce NOW ends a session after about 8 minutes without input. Nudge every
# 5 minutes; a skipped nudge retries every 15 seconds inside the 3-minute margin.
AFK_INTERVAL = 300
AFK_RETRY = 15
AFK_PLAYING_MS = 1000   # input this recent while GFN is focused means the user is playing
AFK_QUIET_MS = 1500     # never switch focus while the user is typing or clicking elsewhere
AFK_SETTLE_MS = 250     # GFN's stream needs a moment after focus before it takes input
DESKTOP_WAIT_S = 2      # longest wait for a virtual desktop switch to finish
_afk_due = None
_afk_started = None
_afk_switching = False
_watching_vpn = False


def afk_active():
    return _afk_due is not None


def run_utility(program, command):
    global _afk_due, _afk_started
    if (program, command) == ('gfn-anti-afk', 'toggle'):
        _afk_due = _afk_started = time.monotonic() if _afk_due is None else None
    else:
        raise ValueError('This utility is unavailable on Windows.')


def toggle_hotspot():
    from windows_vpn import POWERSHELL
    with file_lock(RUNTIME / 'hotspot.lock'):
        if macro_input_active():
            raise ValueError('Finish macro recording or playback first.')
        script = Path(__file__).with_name('windows_hotspot.ps1')
        result = subprocess.run([str(POWERSHELL), '-NoProfile', '-NonInteractive',
                                 '-ExecutionPolicy', 'Bypass', '-File', str(script)],
                                capture_output=True, check=False, timeout=30,
                                creationflags=subprocess.CREATE_NO_WINDOW)
        if result.returncode:
            raise ValueError('Windows could not switch Mobile Hotspot.')


def start_calibration(game):
    window = next((current for current in all_windows()
                   if current.address == game.address and current.title == game.title
                   and login.is_gfn_session(current)), None)
    if window is None:
        raise ValueError('Focus the game you want to calibrate and try again.')
    _, profiles = login.load_profiles()
    login.calibrate_profile(profiles, window=window)


def capture_calibration(picker):
    try:
        complete = login.capture_calibration_point(picker.legacy_profiles)
    except (login.LoginError, OSError, ValueError, KeyError, TypeError) as error:
        picker.calibration_error = picker.message = str(error)
        return
    picker.calibration_error = ''
    if complete:
        picker.scan()
        picker.message = 'Calibration saved.'
        if picker.calibration_widget:
            picker.calibration_widget.hide()


def cancel_calibration(picker):
    if not login.CALIBRATION_STATE.is_file():
        return False
    login.cancel_calibration()
    picker.calibration_error = ''
    picker.message = 'Calibration cancelled.'
    if picker.calibration_widget:
        picker.calibration_widget.hide()
    return True


def configure_calibration():
    login.STATE_DIR = STATE
    login.CALIBRATION_STATE = STATE / 'calibration.json'


def calibration_progress():
    try:
        state = login.read_calibration_state()
        index, total = len(state['new_points']), len(state['old_points'])
        address = state['window']['address']
        if not isinstance(address, str) or not 0 <= index < total:
            return None
        labels = login.CALIBRATION_LABELS.get(state['profile'], ())
    except (login.LoginError, KeyError, TypeError):
        return None
    label = labels[index] if index < len(labels) else None
    return address, index + 1, total, label


def show_calibration(picker, window, progress):
    if progress and progress[0] == window.address and not picker.window.get_visible():
        if picker.calibration_widget is None:
            from ui_calibration import CalibrationWidget
            picker.calibration_widget = CalibrationWidget(picker)
        picker.calibration_widget.show_step(window, *progress[1:], picker.calibration_error)
    elif picker.calibration_widget:
        picker.calibration_widget.hide()


def restart_gfn():
    from tool_status import vpn_lock
    from windows_vpn import set_connected
    with file_lock(RUNTIME / 'restart.lock'), vpn_lock():
        if not GFN_EXE.is_file():
            raise ValueError('GeForce NOW is unavailable.')
        if macro_input_active():
            raise ValueError('Finish macro recording or playback first.')
        set_connected(True)  # A VPN failure leaves the current GFN session alone.
        post = api(user, 'PostMessageW', w.BOOL, w.HWND, w.UINT, w.WPARAM, w.LPARAM)
        for window in all_windows():
            hwnd = int(window.address.split('.')[0], 16)
            if not post(hwnd, 0x10, 0, 0):
                raise ValueError('GeForce NOW could not be closed.')
        deadline = time.monotonic() + 15
        while gfn_process_running():
            if time.monotonic() >= deadline:
                raise ValueError('GeForce NOW did not close. Restart was cancelled.')
            time.sleep(.15)
        subprocess.Popen([str(GFN_EXE)], cwd=GFN_EXE.parent)


def _inside(window, x, y):
    return window.x+20 < x < window.x+window.width-20 and window.y+20 < y < window.y+window.height-20


def afk_scope(picker):
    preferences = getattr(picker, 'preferences', None)
    return preferences.data.get('afk_scope', 'always') if preferences is not None else 'always'


def background_allowed(picker):
    """The user can turn off the brief focus switch; then anti-AFK waits for GFN focus."""
    return afk_scope(picker) != 'focused'


def desktop_allowed(picker):
    """'always' may also switch to GFN's virtual desktop for a moment and back."""
    return afk_scope(picker) == 'always'


def hwnd_of(window):
    try:
        return int(window.address.split('.')[0], 16)
    except ValueError:
        return 0


def nearby(games):
    """GFN windows on the desktop being shown; the rest are on other virtual desktops."""
    return [game for game in games if desktops.on_current(hwnd_of(game))]


def maybe_afk(picker, now):
    global _afk_due
    if _afk_due is None or _afk_switching:
        return
    window = active_window()
    focused = login.is_gfn_session(window)
    idle = input_idle_ms()
    if focused and idle < AFK_PLAYING_MS:
        # The user (or a macro) is already giving GFN input: no nudge needed.
        _afk_due = max(_afk_due, now + AFK_INTERVAL)
        return
    if now < _afk_due:
        return
    if (picker.busy or picker.recorder or picker.pending_record or picker.visual.active
            or macro_input_active()):
        _afk_due = now + AFK_RETRY
        return
    if focused:
        x, y = cursor_position()
        if _inside(window, x, y):
            _afk_due = now + AFK_INTERVAL
            _nudge_in_place(picker, window)
            return
        target = window
    else:
        # A minimized GFN session is still alive; only stop once GFN is gone.
        games = all_windows(include_minimized=True)
        if not games:
            _afk_due = None
            return
        if not background_allowed(picker):
            # Nudge soon after the user returns to GFN instead of switching focus.
            _afk_due = now + AFK_RETRY
            return
        here = nearby(games)
        if not here and not desktop_allowed(picker):
            _afk_due = now + AFK_RETRY  # Waits until GFN is on this desktop or focused.
            return
        target = (here or games)[0]
    if idle < AFK_QUIET_MS:
        _afk_due = now + AFK_RETRY
        return
    _afk_due = now + AFK_INTERVAL
    if not focused and not desktops.on_current(hwnd_of(target)):
        _desktop_nudge(picker, target)
    else:
        _brief_nudge(picker, target, switch=not focused)


def _nudge_in_place(picker, window):
    # Relative SendInput motion reaches GFN as real mouse input, also while a
    # game captures and recenters the pointer. Undo it the same way.
    nudge_mouse(8, 0)
    def restore():
        try:
            if active_window().address == window.address and not macro_input_active():
                nudge_mouse(-8, 0)
        except (OSError, login.LoginError):
            pass
        return False
    picker.GLib.timeout_add(150, restore)


def _brief_nudge(picker, target, switch, restore_focus=True, done=None):
    """Bring GFN forward for a moment, nudge the pointer inside it, then put
    focus, pointer and minimized state back exactly as the user left them.

    done runs last, also when the nudge is abandoned; restore_focus=False leaves handing
    focus back to it (the desktop switch does that once it is back on the user's desktop)."""
    global _afk_switching, _afk_due
    hwnd = hwnd_of(target)
    previous = foreground_hwnd() if restore_focus else 0
    try:
        home = cursor_position()
        minimized = switch and is_minimized(hwnd)
        if minimized:
            show_window(hwnd, SW_RESTORE)
        if switch and not bring_to_front(hwnd):
            if minimized:
                show_window(hwnd, SW_SHOWMINNOACTIVE)
            _afk_due = time.monotonic() + AFK_RETRY
            if done:
                done()
            return
    except (OSError, login.LoginError):
        _afk_due = time.monotonic() + AFK_RETRY
        if done:
            done()
        return
    _afk_switching = True
    state = dict(center=None, nudged=False)

    def finish():
        global _afk_switching
        try:
            if state['nudged'] and foreground_hwnd() == hwnd:
                nudge_mouse(-8, 0)
            if state['center'] and cursor_position() == state['center']:
                move_cursor(*home)
            # Hand focus back only if the user has not moved on in the meantime.
            ours = switch and foreground_hwnd() == hwnd
            if minimized and not is_minimized(hwnd):
                show_window(hwnd, SW_SHOWMINNOACTIVE)
            if ours and previous:
                bring_to_front(previous)
        except (OSError, login.LoginError):
            pass
        finally:
            _afk_switching = False
            if done:
                done()
        return False

    def act():
        try:
            if foreground_hwnd() != hwnd or macro_input_active():
                return finish()
            game = as_window(hwnd)
            state['center'] = (game.x + game.width // 2, game.y + game.height // 2)
            move_cursor(*state['center'])
            nudge_mouse(8, 0)
            state['nudged'] = True
        except (OSError, login.LoginError):
            return finish()
        picker.GLib.timeout_add(150, finish)
        return False

    picker.GLib.timeout_add(AFK_SETTLE_MS if switch else 0, act)


def _desktop_nudge(picker, target):
    """GFN is on another virtual desktop: switch there, nudge it like a background GFN window,
    then switch back and hand focus back. Every step gives up if the user moves on."""
    global _afk_switching, _afk_due
    hwnd = hwnd_of(target)
    home, away = desktops.current_desktop(), desktops.desktop_of(hwnd)
    steps = desktops.distance_to(away)
    previous = foreground_hwnd()
    if not steps:
        _afk_due = time.monotonic() + AFK_RETRY
        return
    try:
        desktops.switch_by(steps)
    except (OSError, login.LoginError):
        _afk_due = time.monotonic() + AFK_RETRY
        return
    _afk_switching = True
    deadline = time.monotonic() + DESKTOP_WAIT_S

    def come_back():
        global _afk_switching
        _afk_switching = True
        try:
            # Only undo our own switch: if the user went to another desktop, stay there.
            if desktops.current_desktop() == away:
                desktops.switch_by(-steps)
        except (OSError, login.LoginError):
            _afk_switching = False
            return
        back_by = time.monotonic() + DESKTOP_WAIT_S

        def settled():
            global _afk_switching
            if desktops.current_desktop() != home and time.monotonic() < back_by:
                return True
            try:
                if previous and desktops.current_desktop() == home and foreground_hwnd() != previous:
                    bring_to_front(previous)
            except (OSError, login.LoginError):
                pass
            _afk_switching = False
            return False
        picker.GLib.timeout_add(100, settled)

    def arrived():
        global _afk_switching, _afk_due
        if desktops.on_current(hwnd):
            _afk_switching = False
            _brief_nudge(picker, target, switch=True, restore_focus=False, done=come_back)
            return False
        if time.monotonic() < deadline:
            return True
        _afk_due = time.monotonic() + AFK_RETRY
        come_back()
        return False

    picker.GLib.timeout_add(100, arrived)


def show_afk(picker, window, now, calibrating=False):
    """Keep the anti-AFK HUD in step with the timer; never cover the popup or another HUD."""
    widget = getattr(picker, 'afk_widget', None)
    covered = calibrating or picker.window.get_visible() or any(
        hud is not None and hud.window.get_visible()
        for hud in (picker.recording_widget, picker.playback_widget, picker.calibration_widget))
    if _afk_due is None or covered:
        if widget:
            widget.hide()
        return
    focused = login.is_gfn_session(window)
    games = [] if focused else all_windows(include_minimized=True)
    here = nearby(games)
    game = window if focused else next(iter(here or games), window)
    if widget is None:
        from ui_afk import AfkWidget
        widget = picker.afk_widget = AfkWidget(picker)
    started = _afk_started if _afk_started is not None else now
    if focused:
        mode = 'focused'
    elif not background_allowed(picker):
        mode = 'paused'
    elif here or not games:
        mode = 'background'
    else:
        mode = 'desktop' if desktop_allowed(picker) else 'elsewhere'
    widget.set_state(game, now - started, _afk_due - now, mode)
    if not _afk_switching:
        desktops.keep_on_current(widget.window)  # The HUD follows the user to any desktop.


def monitor_vpn(picker, window):
    global _watching_vpn
    from tool_status import vpn_lock
    from vpn_servers import load_report
    from windows_vpn import network_identity, set_connected, status
    from windows_vpn_broker import latest_profile_report, profiles

    def latest_report():
        return latest_profile_report(profiles(), load_report())

    def post(message):
        def update():
            picker.message = message
            picker.refresh_tool_status()
            return False
        picker.GLib.idle_add(update)

    def same(report):
        direct = report['direct']
        return all(direct.get(key) == value for key, value in network_identity().items())

    try:
        if not status():
            return
        report = latest_report()
        if (not login.direct_connection_is_fastest(report)
                or not 0 <= time.time() - report['tested_at'] <= 86400 or not same(report)):
            return
        post('Without VPN is faster · disconnecting in 10s')
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            time.sleep(.5)
            current = active_window()
            if ((current.address, current.title) != (window.address, window.title)
                    or not status()):
                return
        with vpn_lock():
            current = active_window()
            if ((current.address, current.title) != (window.address, window.title)
                    or not same(report) or not status() or macro_input_active()
                    or latest_report().get('tested_at') != report['tested_at']):
                return
            # A background countdown never prompts for elevation during a game.
            set_connected(False)
        post('Disconnected · without VPN was faster')
    except PermissionError:
        post('Automatic VPN disconnect needs Windows service permission.')
    except (ValueError, OSError, KeyError, subprocess.SubprocessError):
        post('Automatic VPN disconnect cancelled.')
    finally:
        _watching_vpn = False


def tick(picker):
    global _watching_vpn
    try:
        calibration = calibration_progress()
        window = active_window()
        now = time.monotonic()
        if not calibration:
            maybe_afk(picker, now)
        show_calibration(picker, window, calibration)
        show_afk(picker, window, now, bool(calibration))
        if calibration:
            picker.tray.set_tooltip_text(picker.tr('Login calibration {step}/{total}').format(
                step=calibration[1], total=calibration[2]) + ' · Ctrl+Alt+Space')
        elif getattr(picker, '_calibration_hint', False):
            picker.tray.set_tooltip_text(f'GFN Flow · {picker.shortcut_name("picker")}')
        picker._calibration_hint = bool(calibration)
        if _watching_vpn:
            return
        key = (window.address, window.title)
        if login.is_gfn_idle(window):
            picker._last_vpn_game = None
        if login.is_gfn_session(window) and key != getattr(picker, '_last_vpn_game', None):
            picker._last_vpn_game = key
            _watching_vpn = True
            threading.Thread(target=monitor_vpn, args=(picker, window), daemon=True).start()
    except (OSError, login.LoginError):
        pass
