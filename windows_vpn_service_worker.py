"""Fixed operations invoked by the GFN Flow Windows VPN service."""
import json
import os
from pathlib import Path
import subprocess
import sys
import time
from uuid import uuid4

ROOT = Path(__file__).resolve().parents[1]
DATA = ROOT / 'data'
if __name__ == '__main__':
    os.environ['APPDATA'] = str(DATA)
    os.environ['LOCALAPPDATA'] = str(DATA)

import windows_vpn as vpn
from vpn_servers import SearchCancelled, load_report, optimize
from windows_vpn_profiles import (COUNTRIES, FRAME_LIMIT, LEGACY, PROVIDERS,
                                  active_profile, atomic_text, parse_config, profile_path)

PROFILE_DIR = DATA / 'MacroStudioNative' / 'vpn'
REVISION = 'nord-jp.revision'
BOOT_PREF = 'boot-auto.json'
BOOT_REPORT = 'boot-comparison.json'


class Cancellation:
    def __init__(self, path):
        self.path = path

    def is_set(self):
        return self.path.exists()

    def wait(self, seconds):
        deadline = time.monotonic() + seconds
        while not self.is_set():
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                return False
            time.sleep(min(.05, remaining))
        return True


class BootCancellation(Cancellation):
    def __init__(self, path):
        super().__init__(path)
        self.deadline = time.monotonic() + 75
        self.next_check = 0
        self.game_started = False

    def is_set(self):
        now = time.monotonic()
        if self.game_started or now >= self.deadline or super().is_set():
            return True
        if now >= self.next_check:
            self.next_check = now + 5
            # The service runs in Session 0, so its window list cannot see the game.
            command = "if (Get-Process -Name GeForceNOW,GeForceNOWStreamer -ErrorAction SilentlyContinue) { 'running' }"
            try:
                result = subprocess.run([str(vpn.POWERSHELL), '-NoProfile', '-NonInteractive', '-Command', command],
                                        capture_output=True, text=True, check=True, timeout=6,
                                        creationflags=subprocess.CREATE_NO_WINDOW)
                self.game_started = result.stdout.strip() == 'running'
            except (OSError, subprocess.SubprocessError):
                self.game_started = True
        return self.game_started


def send(kind, **values):
    print(json.dumps({'type': kind, **values}), flush=True)


def benchmark_id():
    try:
        return (PROFILE_DIR / REVISION).read_text(encoding='ascii')
    except FileNotFoundError:
        return None


def boot_preference():
    try:
        saved = json.loads((PROFILE_DIR / BOOT_PREF).read_text(encoding='utf-8'))
        if (isinstance(saved, dict) and type(saved.get('enabled')) is bool
                and (saved.get('handled') is None or isinstance(saved['handled'], str))
                and type(saved.get('compare', False)) is bool):
            return {'enabled': saved['enabled'], 'handled': saved.get('handled'),
                    'compare': saved.get('compare', False)}
    except (OSError, ValueError):
        pass
    return {'enabled': False, 'handled': None, 'compare': False}


def boot_id():
    command = ("$ErrorActionPreference='Stop'; "
               "(Get-CimInstance -ClassName Win32_OperatingSystem -Property LastBootUpTime "
               "-OperationTimeoutSec 5).LastBootUpTime.ToUniversalTime().Ticks")
    try:
        result = subprocess.run([str(vpn.POWERSHELL), '-NoProfile', '-NonInteractive', '-Command', command],
                                capture_output=True, text=True, check=True, timeout=10,
                                creationflags=subprocess.CREATE_NO_WINDOW)
        identity = result.stdout.strip()
        if identity.isascii() and identity.isdigit():
            return identity
    except (OSError, subprocess.SubprocessError):
        pass
    raise ValueError('Could not determine when Windows restarted.')


def save_boot_preference(enabled, handled, compare=False):
    atomic_text(PROFILE_DIR / BOOT_PREF, json.dumps({'enabled': enabled, 'handled': handled, 'compare': compare}))


def change_boot_preference(payload):
    if (not isinstance(payload, dict) or payload.keys() not in ({'enabled'}, {'compare'})
            or type(next(iter(payload.values()))) is not bool):
        raise ValueError('Choose whether to connect VPN after restart.')
    saved = boot_preference()
    if 'compare' in payload:
        compare = payload['compare']
        if compare and (not saved['enabled'] or active_profile(PROFILE_DIR) != LEGACY
                        or not profile_path(PROFILE_DIR, *LEGACY).is_file()):
            raise ValueError('Enable auto-connect for NordVPN Japan before choosing startup comparison.')
        save_boot_preference(saved['enabled'], saved['handled'], compare)
        return catalog()
    enabled = payload['enabled']
    if enabled:
        if not profile_path(PROFILE_DIR, *active_profile(PROFILE_DIR)).is_file():
            raise ValueError('Select a VPN profile before enabling auto-connect.')
        if not saved['enabled']:
            # Enabling the switch starts with the next boot, even if this service restarts now.
            save_boot_preference(True, boot_id(), saved['compare'])
    elif saved['enabled']:
        save_boot_preference(False, saved['handled'], saved['compare'])
    return catalog()


def claim_boot(selection=LEGACY):
    saved = boot_preference()
    if not saved['enabled'] or not vpn.PROFILE.is_file():
        return {}
    try:
        identity = boot_id()
    except ValueError:
        return {'boot': 'retry'}
    if saved.get('handled') == identity:
        return {}
    # Claim before trying the network, so restarting this service cannot reconnect later.
    save_boot_preference(True, identity, saved['compare'])
    return {'boot': 'compare' if saved['compare'] and selection == LEGACY else 'claimed'}


def suppress_boot():
    saved = boot_preference()
    if saved['enabled']:
        try:
            identity = boot_id()
            if saved.get('handled') != identity:
                save_boot_preference(True, identity, saved['compare'])
        except (OSError, ValueError):
            pass  # A boot preference must never prevent an explicit F10 action.


def catalog():
    selection = active_profile(PROFILE_DIR)
    revision = benchmark_id()
    boot = boot_preference()
    report = load_report(PROFILE_DIR / BOOT_REPORT) if selection == LEGACY else {}
    return {
        'active': selection,
        'benchmark_id': revision,
        'boot_auto': boot['enabled'],
        'boot_compare': boot['compare'],
        'boot_report': report if report.get('profile_revision') == revision else {},
        'profiles': [(provider, country) for provider in PROVIDERS for country in COUNTRIES
                     if profile_path(PROFILE_DIR, provider, country).is_file()],
    }


def compare_at_boot(selection):
    saved = boot_preference()
    if (not saved['enabled'] or not saved['compare'] or selection != LEGACY
            or not vpn.PROFILE.is_file() or vpn.service('query') not in (0, 1)):
        return {}
    cancel = BootCancellation(DATA / 'cancel')
    if cancel.is_set():
        return {}
    try:
        vpn.managed_routes()
    except (OSError, ValueError, vpn.login.LoginError):
        return {'boot': 'retry'}
    try:
        report = optimize([], cancel=cancel)
        report['profile_revision'] = benchmark_id()
        atomic_text(PROFILE_DIR / BOOT_REPORT, json.dumps(report))
    except (SearchCancelled, OSError, ValueError, subprocess.SubprocessError, vpn.login.LoginError):
        # A comparison failure must not block the normal boot connection.
        pass
    return {}


def change_profile(op, payload):
    fields = {'provider', 'country', 'config'} if op == 'i' else {'provider', 'country'}
    if not isinstance(payload, dict) or payload.keys() != fields:
        raise ValueError('Choose a VPN provider and country.')
    provider, country = payload['provider'], payload['country']
    path = profile_path(PROFILE_DIR, provider, country)
    current = active_profile(PROFILE_DIR)
    if op == 'i':
        if (provider, country) == current and vpn.service('query') not in (0, 1):
            raise ValueError('Disconnect the VPN before replacing the active profile.')
        config = parse_config(payload['config'])
        if (provider, country) == LEGACY:
            atomic_text(PROFILE_DIR / REVISION, uuid4().hex)
        vpn.save_profile(config, path)
    else:
        if not path.is_file():
            raise ValueError('Import a WireGuard profile in VPN settings first.')
        if (provider, country) != current:
            if vpn.service('query') not in (0, 1):
                raise ValueError('Disconnect the VPN before changing profiles.')
            atomic_text(PROFILE_DIR / 'selected.json', json.dumps([provider, country]))
    return catalog()


def run(op, payload=None):
    if vpn.account_sid() != 'S-1-5-18':
        raise ValueError('The VPN worker must run as its installed service.')
    vpn.SERVICE_WORKER = True
    if op == 'p':
        return catalog()
    if op in ('i', 'u'):
        return change_profile(op, payload)
    if op == 'a':
        return change_boot_preference(payload)
    selection = active_profile(PROFILE_DIR)
    vpn.PROFILE = profile_path(PROFILE_DIR, *selection)
    if op == 'k':
        return claim_boot(selection)
    if op == 'v':
        return compare_at_boot(selection)
    if op == 'r':
        if boot_preference()['enabled'] and vpn.PROFILE.is_file():
            try:
                vpn.set_connected(True)
            except (OSError, ValueError, subprocess.SubprocessError):
                return {'boot': 'retry'}
        return {}
    if op == 'x':
        if vpn.service('query', vpn.PROBE):
            vpn.wireguard('/uninstalltunnelservice', vpn.PROBE)
            vpn.wait_state(vpn.PROBE, (0,))
        vpn.PROBE.unlink(missing_ok=True)
        return {}
    if op == '1':
        suppress_boot()
        vpn.set_connected(True)
    elif op == '0':
        suppress_boot()
        vpn.set_connected(False)
    elif op == 'b':
        if selection != LEGACY:
            raise ValueError('Server comparison is available for NordVPN Japan.')
        if vpn.service('query', vpn.PROBE):
            run('x')
        report = optimize([], lambda *values: send('progress', values=values),
                          Cancellation(DATA / 'cancel'), allow_in_game=True)
        report['profile_revision'] = benchmark_id()
        return {'report': report}
    else:
        raise ValueError('Unsupported VPN operation.')
    return {}


if __name__ == '__main__':
    try:
        operation = sys.argv[1]
        payload = json.loads(sys.stdin.buffer.read(FRAME_LIMIT + 1)) if operation in ('i', 'u', 'a') else None
        send('done', **run(operation, payload))
    except SearchCancelled:
        send('cancelled')
    except Exception as exc:
        send('error', message=str(exc) if type(exc) is ValueError else 'The VPN service could not complete the request.')
        sys.exit(1)
