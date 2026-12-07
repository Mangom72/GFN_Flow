"""GFN restart, calibration and the scoped utility controls on Windows."""
import ctypes as c
from ctypes import wintypes as w
from pathlib import Path
import subprocess
import threading
import time

from detection import login
from input_activity import macro_input_active
from windows_host import RUNTIME, STATE, file_lock
from windows_input import GFN_EXE, active_window, all_windows, api, cursor_position, gfn_process_running, nudge_mouse, user

AFK_INTERVAL = 180
_afk_due = None
_afk_started = None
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


def maybe_afk(picker, now):
    global _afk_due
    if _afk_due is None or now < _afk_due:
        return
    _afk_due = now + AFK_INTERVAL
    if (picker.busy or picker.recorder or picker.pending_record or picker.visual.active
            or macro_input_active()):
        return
    window = active_window()
    if not login.is_gfn_session(window):
        # A minimized GFN session is still alive; only stop once GFN is gone.
        if not all_windows(include_minimized=True):
            _afk_due = None
        return
    x, y = cursor_position()
    if not (window.x+20 < x < window.x+window.width-20 and window.y+20 < y < window.y+window.height-20):
        return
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
    game = window if focused else next(iter(all_windows(include_minimized=True)), window)
    if widget is None:
        from ui_afk import AfkWidget
        widget = picker.afk_widget = AfkWidget(picker)
    started = _afk_started if _afk_started is not None else now
    widget.set_state(game, now - started, _afk_due - now, not focused)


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
            picker.tray.set_tooltip_text(f'Macro Studio · {picker.shortcut_name("picker")}')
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
