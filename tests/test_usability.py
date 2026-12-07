"""Stage 1 usability: named rows, visible status, prefilled new macros, unsaved-edit guard."""
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from auto_macro import Picker
from detection import login
from macro_library import MacroLibrary, new_macro


class UsabilityTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        secrets = {}
        for name, side_effect in [('store_secret', secrets.__setitem__), ('get_secret', secrets.__getitem__)]:
            mock = patch.object(login, name, side_effect=side_effect)
            mock.start()
            self.addCleanup(mock.stop)
        self.profile = login.Profile('Demo', 'Demo', 'example-account', 'demo-key', 1920, 1080, ['id', 'tab', 'pw', 'enter'])
        self.library = MacroLibrary(Path(self.tmp.name) / 'library.json', [self.profile])
        self.picker = Picker(preview=True, library=self.library)
        self.addCleanup(self.picker.window.destroy)
        self.picker.legacy_profiles = self.picker.profiles = [self.profile]
        self.picker.scan = lambda: None
        self.game = (login.Window('demo', 'Demo', 'GeForceNOW', 0, 0, 1920, 1080), self.profile)

    def studio(self):
        self.picker.manage()
        return self.picker.manager

    def test_status_message_is_visible_under_the_header(self):
        self.picker.message = 'Choose a macro to run for this game.'
        self.picker.render()
        self.assertTrue(self.picker.status_line.get_visible())
        self.assertEqual(self.picker.status_line.get_text(), 'Choose a macro to run for this game.')
        self.picker.message = 'Action stopped: input failed'
        self.picker.update_status_button()
        self.assertIn('error-status', self.picker.status_line.get_style_context().list_classes())
        self.picker.localizer.set_language('ko')
        self.picker.message = 'Choose a macro to run for this game.'
        self.picker.update_status_button()
        self.assertNotEqual(self.picker.status_line.get_text(), 'Choose a macro to run for this game.')
        self.picker.message = ''
        self.picker.update_status_button()
        self.assertFalse(self.picker.status_line.get_visible())

    def test_new_macro_uses_the_detected_game_and_opens_actions(self):
        self.picker.game = self.game
        manager = self.studio()
        draft = manager.new_draft('normal')
        self.assertEqual((draft['game'], draft['title_re']), ('Demo', self.profile.title_re))
        self.assertEqual(draft['name'], 'Demo macro 1')
        manager.edit(draft)
        self.assertEqual(manager.editor.get_children()[0].get_current_page(), 1)
        self.assertEqual(manager.new_draft('login')['name'], 'Demo login')

    def test_new_macro_without_a_game_keeps_a_placeholder_and_save_names_it(self):
        manager = self.studio()
        draft = manager.new_draft('normal')
        self.assertEqual((draft['game'], draft['name']), ('', 'New macro'))
        draft.update(game='Demo', title_re='Demo')
        manager.edit(draft)
        manager.save_draft()
        saved = self.library.get(draft['id'])
        self.assertEqual(saved['name'], 'Demo macro 1')

    def test_back_warns_once_before_discarding_unsaved_edits(self):
        manager = self.studio()
        macro = new_macro('normal')
        macro.update(game='Demo', title_re='Demo')
        manager.edit(macro)
        manager.back()
        self.assertEqual(manager.views.get_visible_child_name(), 'browse')  # Untouched drafts leave at once.
        manager.edit(macro)
        manager.fields['name'].set_text('Changed')
        manager.back()
        self.assertEqual(manager.views.get_visible_child_name(), 'editor')
        self.assertIn('Unsaved changes', manager.notice.get_text())
        manager.back()
        self.assertEqual(manager.views.get_visible_child_name(), 'browse')

    def test_close_keeps_an_unsaved_draft_for_the_next_studio_visit(self):
        manager = self.studio()
        macro = new_macro('normal')
        macro.update(game='Demo', title_re='Demo')
        manager.edit(macro)
        manager.fields['name'].set_text('Changed')
        self.picker.close()
        self.assertEqual(self.picker.stack.get_visible_child_name(), 'picker')
        self.assertIn('Unsaved macro kept', self.picker.message)
        self.picker.manage()
        self.assertEqual(manager.views.get_visible_child_name(), 'editor')
        self.assertEqual(manager.fields['name'].get_text(), 'Changed')

    def test_key_buttons_show_text(self):
        self.picker.game = self.game
        self.picker.render()
        self.picker.quick_lists['login'].select_row(self.picker.quick_lists['login'].get_row_at_index(0))
        labels = {button.get_label() for button in self.picker.quick_footer.get_children()[0].get_children()}
        self.assertIn('Run', labels)
        manager = self.studio()
        manager.edit(manager.new_draft('normal'))
        self.assertEqual(manager.save_button.get_label(), 'Save macro')
        self.assertEqual(manager.record_button.get_label(), 'Record actions')
        self.assertEqual(manager.add_action_button.get_label(), 'Add action')


class FlowTests(unittest.TestCase):
    """Stage 2: one-click recording, folded advanced settings, Run that runs or queues."""
    setUp = UsabilityTests.setUp
    studio = UsabilityTests.studio

    def test_record_button_arms_at_once(self):
        manager = self.studio()
        macro = new_macro('normal')
        macro.update(game='Demo', title_re='Demo')
        manager.edit(macro)
        manager.record_button.clicked()
        self.assertIs(self.picker.pending_record, manager)
        self.assertEqual(manager.action_stack.get_visible_child_name(), 'record')
        self.assertFalse(self.picker.window.get_visible())

    def test_armed_recording_shows_the_hud_before_f9(self):
        manager = self.studio()
        macro = new_macro('normal')
        macro.update(game='Demo', title_re='Demo')
        manager.edit(macro)
        manager.record_button.clicked()
        hud = self.picker.recording_widget
        self.assertIsNotNone(hud)
        self.assertTrue(hud.armed and hud.window.get_visible())
        self.assertEqual(hud.count.get_text(), 'Press F9 in the game to start recording')
        self.assertFalse(hud.clock.get_visible() or hud.shortcut.get_visible())
        self.picker.localizer.set_language('ko')
        self.assertEqual(hud.count.get_text(), '게임에서 F9를 누르면 녹화 시작')
        self.picker.cancel_recording()
        self.assertFalse(hud.window.get_visible())

    def test_recording_hud_leaves_armed_mode_when_capture_starts(self):
        manager = self.studio()
        macro = new_macro('normal')
        macro.update(game='Demo', title_re='Demo')
        manager.edit(macro)
        manager.record_button.clicked()
        hud = self.picker.recording_widget
        hud.show(self.game[0])
        self.assertFalse(hud.armed)
        self.assertTrue(hud.clock.get_visible() and hud.shortcut.get_visible())
        self.assertEqual(hud.clock.get_text(), '00:00')

    def test_record_button_without_a_game_explains_and_stays(self):
        manager = self.studio()
        manager.edit(new_macro('normal'))
        manager.record_button.clicked()
        self.assertIsNone(self.picker.pending_record)
        self.assertEqual(manager.action_stack.get_visible_child_name(), 'edit')
        self.assertIn('Choose a game', manager.notice.get_text())

    def test_options_button_still_opens_recording_options(self):
        manager = self.studio()
        manager.edit(new_macro('normal'))
        manager.record_options_button.clicked()
        self.assertEqual(manager.action_stack.get_visible_child_name(), 'record')
        self.assertIsNone(self.picker.pending_record)

    def test_popup_records_a_new_macro_for_the_game_in_one_click(self):
        self.picker.game = self.game
        self.picker.render()
        self.assertIsNotNone(self.picker.record_new_button)
        self.picker.record_new_button.clicked()
        manager = self.picker.manager
        self.assertIs(self.picker.pending_record, manager)
        self.assertEqual(manager.draft['game'], 'Demo')
        self.assertEqual(manager.fields['name'].get_text(), 'Demo macro 1')
        self.picker.cancel_recording()

    def test_popup_has_no_record_button_without_a_game(self):
        self.picker.render()
        self.assertIsNone(self.picker.record_new_button)

    def test_timing_and_reference_size_are_folded_unless_changed(self):
        manager = self.studio()
        macro = new_macro('normal')
        macro.update(game='Demo', title_re='Demo')
        manager.edit(macro)
        for key in ('repeat_delay', 'step_delay', 'ref_width', 'ref_height'):
            self.assertTrue(manager.fields[key].is_ancestor(manager.advanced), key)
        self.assertFalse(manager.fields['repeat'].is_ancestor(manager.advanced))
        self.assertFalse(manager.advanced.get_expanded())
        macro['step_delay'] = 40
        manager.edit(macro)
        self.assertTrue(manager.advanced.get_expanded())

    def test_library_run_plays_now_over_its_game_and_queues_otherwise(self):
        manager = self.studio()
        macro = self.library.macros[0]
        from unittest.mock import patch as mock_patch
        for row in manager.rows[0].iterchildren():
            manager.tree.get_selection().select_path(row.path)
        with mock_patch.object(self.picker, 'run_macro') as run:
            manager.act('queue')
            run.assert_not_called()
        self.assertEqual(self.picker.pending, macro['id'])
        self.picker.pending = None
        self.picker.game = self.game
        manager.tree.get_selection().select_path(next(iter(manager.rows[0].iterchildren())).path)
        with mock_patch.object(self.picker, 'run_macro') as run:
            manager.act('queue')
            run.assert_called_once_with(macro)
        self.assertIsNone(self.picker.pending)


class PlacementTests(unittest.TestCase):
    """Stage 3: features live where they are used."""
    setUp = UsabilityTests.setUp
    studio = UsabilityTests.studio

    def test_studio_keeps_only_everyday_tabs(self):
        manager = self.studio()
        names = [manager.tabs.get_tab_label(manager.tabs.get_nth_page(i)).get_accessible().get_name()
                 for i in range(manager.tabs.get_n_pages())]
        self.assertEqual(names, ['Library', 'History', 'Visual Workflows'])

    def test_rare_popup_tools_sit_in_the_more_menu(self):
        self.picker.render()
        Gtk = self.picker.Gtk
        items = self.picker.tools_more.get_popup().get_children()
        for key in ('calibrate', 'restart'):
            self.assertIsInstance(self.picker.tool_buttons[key], Gtk.MenuItem)
            self.assertIn(self.picker.tool_buttons[key], items)
        self.assertEqual(self.picker.tools_more.get_accessible().get_name(), 'More tools')

    def test_login_accounts_open_from_the_editor_and_back_returns_to_it(self):
        manager = self.studio()
        macro = self.library.macros[0]
        manager.edit(macro)
        self.assertTrue(manager.accounts_button.get_sensitive())
        manager.accounts_button.clicked()
        self.assertEqual(manager.views.get_visible_child_name(), 'accounts')
        self.assertEqual(manager.back_target(), 'Back to macro')
        self.assertEqual(manager.login_page.target.get_active_id(), macro['id'])
        self.assertEqual(manager.login_page.account.get_text(), self.profile.user)
        manager.back()
        self.assertEqual(manager.views.get_visible_child_name(), 'editor')
        self.assertEqual(manager.draft['id'], macro['id'])
        self.assertTrue(manager.credentials.get_expanded())

    def test_accounts_need_a_saved_unchanged_login_macro(self):
        manager = self.studio()
        manager.edit(new_macro('login'))
        self.assertFalse(manager.accounts_button.get_sensitive())
        manager.edit(self.library.macros[0])
        manager.fields['name'].set_text('Renamed')
        manager.accounts_button.clicked()
        self.assertEqual(manager.views.get_visible_child_name(), 'editor')
        self.assertEqual(manager.notice.get_text(), 'Save or discard your changes before managing accounts.')

    def test_game_blacklist_lives_in_settings(self):
        from ui_game_blacklist import GameBlacklistPage
        self.picker.show_settings()
        page = self.picker.settings_page.blacklist
        self.assertIsInstance(page, GameBlacklistPage)
        self.assertEqual([row.game_name for row in page.detected.get_children()], ['Demo'])
        self.assertIn('Game detection', self.picker.settings_page.info)

    def test_visual_workflows_explain_themselves(self):
        from ui_localization import KO
        from ui_visual_workflows import VISUAL_INFO
        self.assertIn(VISUAL_INFO, KO)
        self.assertIn('Acts when a chosen image appears on the game screen.', KO)


if __name__ == '__main__':
    unittest.main()
