import base64
from pathlib import Path
import socket
import sys
import tempfile
import unittest
from unittest.mock import patch

from windows_vpn_profiles import LEGACY, active_profile, endpoint_ipv4, parse_config, profile_path


PRIVATE = base64.b64encode(bytes(range(32))).decode()
PUBLIC = base64.b64encode(bytes(range(32, 64))).decode()


def profile(address='10.2.0.2/32, fd00::2/128', endpoint='vpn.example.com:51820', extra=''):
    return f"""# Downloaded profile
[Interface]
PrivateKey = {PRIVATE}
Address = {address}
DNS = 10.2.0.1
{extra}
[Peer]
PublicKey = {PUBLIC}
AllowedIPs = 0.0.0.0/0, ::/0
Endpoint = {endpoint}
PersistentKeepalive = 25
"""


class WireGuardProfileTests(unittest.TestCase):
    def test_accepts_single_peer_ipv4_and_dual_stack_downloads(self):
        for name, source, address in (
                ('Proton', profile(), '10.2.0.2/32'),
                ('Mullvad', profile('10.65.1.2/32, fc00:bbbb:bbbb:bb01::2/128', '8.8.4.4:51820'), '10.65.1.2/32'),
                ('Surfshark', profile('10.14.0.2/16', 'jp-tok.prod.surfshark.com:51820'), '10.14.0.2/32'),
                ('Nord', profile('10.5.0.2/32', 'jp123.nordvpn.com:51820'), '10.5.0.2/32')):
            with self.subTest(name=name):
                parsed = parse_config(source)
                self.assertEqual(dict(parsed['Interface']), {'Address': address, 'PrivateKey': PRIVATE})
                self.assertNotIn('AllowedIPs', parsed['Peer'])
                self.assertEqual(parsed['Peer']['PersistentKeepalive'], '25')

    def test_rejects_settings_that_cannot_be_given_to_wireguard(self):
        for source in (
                profile(extra='PostUp = arbitrary text'), profile(extra='Table = off'),
                profile() + '\n[Peer]\nPublicKey = duplicate',
                profile(address='192.0.2.42/32'), profile(address='::1/128'),
                profile(endpoint='127.0.0.1:51820'), profile(endpoint='224.0.0.1:51820'),
                profile(endpoint='vpn.example.com:65536'), profile(extra='MTU = 1400\n  extra'),
                profile().replace(PRIVATE, 'malformed'), profile() + '#' * 8192):
            with self.assertRaisesRegex(ValueError, 'single-server'):
                parse_config(source)

    def test_dns_answer_is_public_and_pinned_before_install(self):
        with patch('windows_vpn_profiles.socket.getaddrinfo') as resolve:
            resolve.return_value = [(0, 0, 0, '', ('8.8.4.4', 51820))]
            self.assertEqual(endpoint_ipv4('vpn.example.com:51820'), '8.8.4.4:51820')
            resolve.assert_called_once_with('vpn.example.com.', 51820, socket.AF_INET, socket.SOCK_DGRAM)
            resolve.return_value += [(0, 0, 0, '', ('192.168.1.1', 51820))]
            with self.assertRaisesRegex(ValueError, 'public IPv4'):
                endpoint_ipv4('vpn.example.com:51820')

    def test_path_uses_only_catalog_values_and_preserves_legacy_name(self):
        root = Path('vpn')
        self.assertEqual(profile_path(root, *LEGACY), root / 'gfn-jp.conf')
        self.assertEqual(profile_path(root, 'proton', 'JP'), root / 'profiles' / 'proton-JP.conf')
        for pair in (('proton', '../JP'), ('../proton', 'JP'), ('express', 'JP'), ([], 'JP')):
            with self.assertRaises(ValueError):
                profile_path(root, *pair)


@unittest.skipUnless(sys.platform == 'win32', 'Windows VPN service')
class ProfileServiceTests(unittest.TestCase):
    def test_startup_comparison_is_a_separate_opt_in_for_nordvpn_japan(self):
        import windows_vpn_service_worker as worker
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            selected = profile_path(root, *LEGACY)
            selected.write_text(profile(), encoding='utf-8')
            with (patch.object(worker, 'PROFILE_DIR', root),
                  patch.object(worker.vpn, 'PROFILE', selected),
                  patch.object(worker, 'boot_id', return_value='100') as identity):
                with self.assertRaisesRegex(ValueError, 'Enable auto-connect'):
                    worker.change_boot_preference({'compare': True})
                self.assertFalse(worker.change_boot_preference({'enabled': True})['boot_compare'])
                self.assertTrue(worker.change_boot_preference({'compare': True})['boot_compare'])
                self.assertEqual(worker.claim_boot(), {})
                identity.return_value = '200'
                self.assertEqual(worker.claim_boot(), {'boot': 'compare'})
                self.assertEqual(worker.claim_boot(), {})
                self.assertTrue(worker.change_boot_preference({'enabled': False})['boot_compare'])
                identity.return_value = '300'
                self.assertEqual(worker.claim_boot(), {})

    def test_boot_comparison_waits_for_network_and_saves_a_report_without_touching_a_live_tunnel(self):
        import windows_vpn_service_worker as worker
        from windows_vpn_broker import latest_profile_report
        winner = dict(hostname='jp123.nordvpn.com', city='Tokyo', samples=8, failures=0,
                      latency=20, variation=1)
        report = dict(version=2, tested_at=200, best=winner, results=[winner], direct=dict(winner))
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            selected = profile_path(root, *LEGACY)
            selected.write_text(profile(), encoding='utf-8')
            with (patch.object(worker, 'PROFILE_DIR', root),
                  patch.object(worker.vpn, 'PROFILE', selected),
                  patch.object(worker.vpn, 'service', return_value=4) as service,
                  patch.object(worker.vpn, 'managed_routes', side_effect=[OSError('offline'), []]),
                  patch.object(worker, 'BootCancellation') as cancellation,
                  patch.object(worker, 'optimize', return_value=report) as scan):
                worker.save_boot_preference(True, '200', True)
                self.assertEqual(worker.compare_at_boot(LEGACY), {})
                scan.assert_not_called()
                service.return_value = 0
                cancellation.return_value.is_set.return_value = True
                self.assertEqual(worker.compare_at_boot(LEGACY), {})
                scan.assert_not_called()
                cancellation.return_value.is_set.return_value = False
                self.assertEqual(worker.compare_at_boot(LEGACY), {'boot': 'retry'})
                self.assertEqual(worker.compare_at_boot(LEGACY), {})
                scan.assert_called_once()
                catalog = worker.catalog()
                self.assertEqual(catalog['boot_report']['best'], winner)
                self.assertEqual(latest_profile_report(catalog, {**report, 'tested_at': 100}), report)
                self.assertEqual(latest_profile_report(catalog, {**report, 'tested_at': 300})['tested_at'], 300)

    def test_boot_opt_in_waits_for_a_new_boot_and_claims_it_once(self):
        import windows_vpn_service_worker as worker
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            selected = profile_path(root, *LEGACY)
            with (patch.object(worker, 'PROFILE_DIR', root),
                  patch.object(worker.vpn, 'PROFILE', selected),
                  patch.object(worker, 'boot_id', return_value='100') as identity):
                self.assertFalse(worker.catalog()['boot_auto'])
                with self.assertRaisesRegex(ValueError, 'Select a VPN profile'):
                    worker.change_boot_preference({'enabled': True})
                selected.write_text(profile(), encoding='utf-8')
                self.assertTrue(worker.change_boot_preference({'enabled': True})['boot_auto'])
                self.assertEqual(worker.claim_boot(), {})
                identity.return_value = '200'
                self.assertEqual(worker.claim_boot(), {'boot': 'claimed'})
                self.assertEqual(worker.claim_boot(), {})
                identity.return_value = '300'
                worker.suppress_boot()
                self.assertEqual(worker.claim_boot(), {})
                self.assertFalse(worker.change_boot_preference({'enabled': False})['boot_auto'])
                identity.return_value = '400'
                self.assertEqual(worker.claim_boot(), {})

    def test_boot_connection_retries_when_unavailable_and_stops_when_disabled(self):
        import windows_vpn_service_worker as worker
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            selected = profile_path(root, *LEGACY)
            selected.write_text(profile(), encoding='utf-8')
            with (patch.object(worker, 'PROFILE_DIR', root),
                  patch.object(worker.vpn, 'PROFILE', selected),
                  patch.object(worker.vpn, 'SERVICE_WORKER', False),
                  patch.object(worker.vpn, 'account_sid', return_value='S-1-5-18'),
                  patch.object(worker.vpn, 'set_connected', side_effect=[OSError('network unavailable'), None]) as connect):
                worker.save_boot_preference(True, '200')
                self.assertEqual(worker.run('r'), {'boot': 'retry'})
                self.assertEqual(worker.run('r'), {})
                self.assertEqual(connect.call_count, 2)
                connect.assert_called_with(True)
                worker.change_boot_preference({'enabled': False})
                self.assertEqual(worker.run('r'), {})
                self.assertEqual(connect.call_count, 2)

    def test_import_does_not_switch_a_live_tunnel_and_selection_persists(self):
        from windows_vpn_service_worker import change_profile
        from windows_vpn import save_profile
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            save_profile(parse_config(profile()), profile_path(root, *LEGACY))
            with (patch('windows_vpn_service_worker.PROFILE_DIR', root),
                  patch('windows_vpn_service_worker.vpn.service', return_value=4) as state):
                result = change_profile('i', {'provider': 'proton', 'country': 'JP', 'config': profile()})
                self.assertEqual(result['active'], LEGACY)
                self.assertIn(('proton', 'JP'), result['profiles'])
                self.assertNotIn(PRIVATE, str(result))
                proton = {'provider': 'proton', 'country': 'JP'}
                with self.assertRaisesRegex(ValueError, 'Disconnect'):
                    change_profile('u', proton)
                state.return_value = 0
                change_profile('u', proton)
                self.assertEqual(active_profile(root), ('proton', 'JP'))
                self.assertEqual(change_profile('u', {'provider': 'nord', 'country': 'JP'})['active'], LEGACY)
                with self.assertRaisesRegex(ValueError, 'Import'):
                    change_profile('u', {'provider': 'mullvad', 'country': 'JP'})
                self.assertEqual(active_profile(root), LEGACY)
