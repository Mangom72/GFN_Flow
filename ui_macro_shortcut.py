"""Shortcut field in the macro editor.

A macro key runs that macro while its game is the focused GFN window. Macros of different games
may share a key; no macro may take a key that Settings uses for the app-wide shortcuts.
"""
from preferences import shortcut_error, shortcut_label


class MacroShortcutField:
    def __init__(self, manager, value):
        self.manager, self.picker = manager, manager.picker
        self.value = value or ''
        self.capturing = False
        self.status = ''
        Gtk = self.picker.Gtk
        self.root = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=4)
        self.root.pack_start(self.picker.label('Shortcut', 'field-label'), False, False, 0)
        row = Gtk.Box(spacing=6)
        self.button = Gtk.Button()
        self.button._user_content = True  # refresh() translates "Not set" itself.
        self.button.set_size_request(110, -1)
        self.button.connect('clicked', lambda *_: self.begin())
        row.pack_start(self.button, False, False, 0)
        self.clear_button = self.picker.button('Clear shortcut', self.clear)
        row.pack_start(self.clear_button, False, False, 0)
        self.root.pack_start(row, False, False, 0)
        hint = self.picker.label('Runs this macro while its game is focused in GFN. '
                                 'Other games may use the same key.', 'muted')
        hint.set_line_wrap(True)
        hint.set_max_width_chars(34)
        self.root.pack_start(hint, False, False, 0)
        self.notice = self.picker.label('', 'input-error', localize=False)
        self.notice.set_line_wrap(True)
        self.notice.set_max_width_chars(34)
        self.notice.set_no_show_all(True)
        self.root.pack_start(self.notice, False, False, 0)
        self.root.connect('destroy', lambda *_: self.cancel())
        self.picker.localizer.bind(self.root, 'render', lambda _: self.refresh())
        self.refresh()

    def refresh(self):
        tr = self.picker.tr
        self.button.set_label(tr('Press a key…') if self.capturing else self.value or tr('Not set'))
        self.button.get_accessible().set_name(f'{tr("Shortcut")}: {self.button.get_label()}')
        self.clear_button.set_sensitive(bool(self.value))
        self.notice.set_text(tr(self.status))
        self.notice.set_visible(bool(self.status))

    def hotkeys(self):
        return getattr(self.picker, 'hotkeys', None)

    def begin(self):
        if self.capturing:
            self.cancel()
            return
        self.capturing = True
        self.status = 'Use F1–F12 with optional Ctrl, Alt or Shift. Esc cancels.'
        hotkeys = self.hotkeys()
        if hotkeys:
            # App-wide keys arrive here instead of running, so pressing one can be explained.
            hotkeys.capturing = True
            hotkeys.capture = self.capture_chord
        self.refresh()

    def cancel(self, status=''):
        if self.capturing:
            self.capturing = False
            hotkeys = self.hotkeys()
            if hotkeys and hotkeys.capture == self.capture_chord:
                hotkeys.capturing = False
                hotkeys.capture = None
        self.status = status
        try:
            self.refresh()
        except Exception:
            pass  # The editor was destroyed with the field.

    def clear(self):
        self.value = ''
        self.cancel()

    def key(self, event):
        """Handle a key press while capturing; False when not capturing."""
        if not self.capturing:
            return False
        from gi.repository import Gdk
        if event.keyval == Gdk.KEY_Escape:
            self.cancel()
        elif event.keyval in (Gdk.KEY_BackSpace, Gdk.KEY_Delete):
            self.clear()
        elif event.keyval in (Gdk.KEY_Control_L, Gdk.KEY_Control_R, Gdk.KEY_Alt_L,
                              Gdk.KEY_Alt_R, Gdk.KEY_Shift_L, Gdk.KEY_Shift_R):
            pass
        elif (Gdk.KEY_F1 <= event.keyval <= Gdk.KEY_F12 and not event.state & (
                Gdk.ModifierType.SUPER_MASK | Gdk.ModifierType.META_MASK | Gdk.ModifierType.MOD4_MASK)):
            masks = Gdk.ModifierType
            modifiers = sum(flag for mask, flag in ((masks.MOD1_MASK, 1), (masks.CONTROL_MASK, 2),
                                                    (masks.SHIFT_MASK, 4)) if event.state & mask)
            self.capture_chord((modifiers, event.keyval - Gdk.KEY_F1 + 0x70))
        else:
            self.status = 'Use F1–F12 with optional Ctrl, Alt or Shift. Esc cancels.'
            self.refresh()
        return True

    def capture_chord(self, chord):
        if not self.capturing:
            return
        modifiers, key = chord
        candidate = shortcut_label(chord) if modifiers <= 7 and 0x70 <= key <= 0x7b else ''
        error = shortcut_error('macro', candidate) if candidate else 'Choose F1–F12, with optional Ctrl, Alt or Shift.'
        if not error:
            error = self.conflict(candidate)
        if error:
            self.status = error
            self.refresh()
            return
        self.value = candidate
        self.cancel()

    def conflict(self, label=None):
        """Why label (default: the chosen key) cannot be used, translated; None when it can."""
        label = self.value if label is None else label
        if not label:
            return None
        manager = self.manager
        library = manager.library
        if label in library.reserved_shortcuts():
            return self.picker.tr('That key is already an app shortcut in Settings. Choose another key.')
        game = manager.fields['game'].get_text().strip() if 'game' in manager.fields else ''
        other = library.shortcut_owner(dict(id=manager.draft['id'], shortcut=label,
                                            game=game or manager.draft.get('game', '')))
        if other:
            return self.picker.tr('"{name}" already uses {key} for this game.').format(name=other['name'], key=label)
        return None
