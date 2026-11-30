"""Click-through instructions for the next Windows login calibration point."""
from ui_recording import RecordingWidget


class CalibrationWidget(RecordingWidget):
    def __init__(self, picker):
        self.step, self.total, self.target, self.error = 1, 1, None, ''
        super().__init__(picker, title='Login calibration', namespace='gfn-calibration',
                         icon='find-location-symbolic')
        row = self.count.get_parent()
        row.remove(self.clock)
        row.remove(self.shortcut)
        self.count.set_width_chars(0)
        self.latest.set_width_chars(28)
        self.latest.set_max_width_chars(42)
        self.latest.set_ellipsize(0)
        self.latest.set_line_wrap(True)
        self.surface.pack_start(picker.label('F9 cancels calibration.', 'muted'), False, False, 0)
        self.window.set_size_request(270, -1)

    def show_step(self, game, step, total, target, error):
        self.step, self.total, self.target, self.error = step, total, target, error
        if self.window.get_visible():
            self.render()
        else:
            self.show(game)

    def render(self):
        picker = self.picker
        heading = picker.tr('Login calibration {step}/{total}').format(step=self.step, total=self.total)
        target = self.target if picker.localizer.language == 'ko' else None
        target = target or picker.tr('click position {step}').format(step=self.step)
        detail = self.error or picker.tr('Point at {target}, then press Ctrl+Alt+Space.').format(target=target)
        self.count.set_text(heading)
        self.latest.set_text(detail)
        self.window.get_accessible().set_description(heading + '. ' + detail)
