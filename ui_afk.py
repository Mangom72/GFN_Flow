"""Click-through anti-AFK HUD: shows that anti-AFK is on and when it nudges next."""
from ui_recording import RecordingWidget, elapsed_text


class AfkWidget(RecordingWidget):
    def __init__(self, picker):
        self.running = self.next_in = 0
        self.mode = 'focused'
        super().__init__(picker, title='Anti-AFK', namespace='gfn-anti-afk',
                         icon='input-mouse-symbolic')
        # Anti-AFK has no stop hotkey; it is turned off from the F9 menu.
        self.count.get_parent().remove(self.shortcut)
        self.count.set_width_chars(0)
        self.latest.set_width_chars(22)
        self.latest.set_max_width_chars(36)
        self.window.set_size_request(220, -1)

    def set_state(self, game, running, next_in, mode):
        """mode: 'focused', 'background' (brief focus switch) or 'paused' (waits for GFN focus)."""
        self.running, self.next_in = max(0, int(running)), max(0, int(next_in))
        self.mode = mode
        if self.window.get_visible():
            self.render()
        else:
            self.show(game)

    def update(self, *_):
        self.render()

    def render(self):
        tr = self.picker.tr
        self.clock.set_text(elapsed_text(self.running))
        self.count.set_text(tr('Anti-AFK on'))
        if self.mode == 'paused':
            detail = tr('Paused · focus GFN')
        else:
            source = 'Next input in {time} · background' if self.mode == 'background' else 'Next input in {time}'
            detail = tr(source).format(time=elapsed_text(self.next_in))
        self.latest.set_text(detail)
        description = tr('Anti-AFK has been on for {elapsed}. Turn it off from the F9 menu.').format(
            elapsed=elapsed_text(self.running)) + ' ' + detail
        self.window.get_accessible().set_description(description)
        self.window.set_tooltip_text(description)
