"""Extraction must not require NTFS per-directory case sensitivity.

The flag can only be set by an elevated account or with Developer Mode, but it
is only needed when an image contains two sibling names that differ solely by
case.  A machine without the privilege used to fail every extraction before the
first byte was written, with ``LayoutError: 无法为本次解包启用 Windows 目录
大小写敏感``.  The worker now treats the flag as best effort and warns instead.
"""
import io
import tempfile
import unittest
from contextlib import redirect_stdout
from pathlib import Path
from unittest import mock

from Scripts.Primary.WorkSpace import ProjectLayout
from Scripts.worker import _extract, _prepare_case_sensitivity


class PrepareCaseSensitivityTests(unittest.TestCase):
    def test_reports_success_without_printing_a_warning(self):
        output = io.StringIO()
        with mock.patch("Scripts.worker.enable_case_sensitive_directory", return_value=True) as enable:
            with redirect_stdout(output):
                self.assertTrue(_prepare_case_sensitivity("C:\\job"))
        enable.assert_called_once_with("C:\\job")
        self.assertEqual(output.getvalue(), "")

    def test_warns_and_continues_when_the_flag_cannot_be_set(self):
        output = io.StringIO()
        with mock.patch("Scripts.worker.enable_case_sensitive_directory", return_value=False):
            with redirect_stdout(output):
                self.assertFalse(_prepare_case_sensitivity("C:\\job"))
        message = output.getvalue()
        self.assertIn("大小写敏感", message)
        self.assertIn("解包将继续", message)
        self.assertIn("无法同时保留", message)


class ExtractWithoutCaseSensitivityTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        root = Path(self.temporary.name)
        self.layout = ProjectLayout(root / "proj").initialize()
        self.stage = ProjectLayout(root / "stage").initialize()

    def test_does_not_try_to_enable_the_flag_when_the_job_root_has_none(self):
        # No sources: _extract reports the empty INPUT instead of returning, but
        # the important part is that it never raises LayoutError or touches the
        # case-sensitivity helper.
        with mock.patch("Scripts.worker.enable_case_sensitive_directory") as enable:
            with self.assertRaises(ValueError) as caught:
                _extract(None, self.layout, self.stage, {}, case_sensitive=False)
        self.assertIn("INPUT", str(caught.exception))
        enable.assert_not_called()

    def test_a_failed_inherited_flag_is_a_warning_not_an_error(self):
        with mock.patch("Scripts.worker.enable_case_sensitive_directory", return_value=False) as enable:
            output = io.StringIO()
            with redirect_stdout(output):
                with self.assertRaises(ValueError) as caught:
                    _extract(None, self.layout, self.stage, {}, case_sensitive=True)
        self.assertIn("INPUT", str(caught.exception))
        self.assertTrue(enable.called)
        self.assertIn("按普通目录继续解包", output.getvalue())


if __name__ == "__main__":
    unittest.main()
