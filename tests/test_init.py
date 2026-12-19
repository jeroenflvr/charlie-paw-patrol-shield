from pathlib import Path
import tempfile
import unittest

from scripts import init


class InitTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        init.write(self.root / "Cargo.toml",
                   '[package]\r\nname = "xiao-starter"\r\n\r\n'
                   '[[bin]]\r\nname = "xiao-starter"\r\n\r\n'
                   '[dependencies]\r\nesp-hal = "1"\r\n')
        init.write(self.root / "Cargo.lock",
                   '[[package]]\nname = "esp-hal"\n\n[[package]]\nname = "xiao-starter"\n')
        init.write(self.root / "Taskfile.yml", "vars:\n  APP: xiao-starter\n")
        init.write(self.root / "README.md",
                   "# Starter\r\n\r\nIntro.\r\n\r\n<!-- template:start -->\r\n"
                   "## Template\r\n<!-- template:end -->\r\n## Prerequisites\r\n")

    def test_renames_project_preserving_line_endings(self):
        init.init(self.root, "my-sensor", "esp32c6", "")

        self.assertEqual(init.read(self.root / "Cargo.toml"),
                         '[package]\r\nname = "my-sensor"\r\n\r\n'
                         '[[bin]]\r\nname = "my-sensor"\r\n\r\n'
                         '[dependencies]\r\nesp-hal = "1"\r\n')
        self.assertIn('name = "my-sensor"', init.read(self.root / "Cargo.lock"))
        self.assertIn('name = "esp-hal"', init.read(self.root / "Cargo.lock"))
        self.assertEqual(init.read(self.root / "Taskfile.yml"), "vars:\n  APP: my-sensor\n")
        self.assertEqual(init.read(self.root / "README.md"),
                         "# my-sensor\r\n\r\nIntro.\r\n\r\n## Prerequisites\r\n")

    def test_rerun_only_updates_defaults_and_refuses_new_name(self):
        init.write(self.root / ".env", "OTHER=1\nBOARD=esp32c6\nPORT=/dev/old\n")
        init.init(self.root, "first", "esp32c6", "")
        init.init(self.root, "", "esp32c5", "/dev/cu.usbmodem1101")

        self.assertEqual(init.read(self.root / ".env"),
                         "OTHER=1\nBOARD=esp32c5\nPORT=/dev/cu.usbmodem1101\n")
        with self.assertRaisesRegex(RuntimeError, "already initialized"):
            init.init(self.root, "second", "esp32c6", "")

    def test_invalid_input_changes_nothing(self):
        for name, board in (("my project", "esp32c6"), ("ok", "esp32")):
            with self.subTest(name=name, board=board), self.assertRaises(RuntimeError):
                init.init(self.root, name, board, "")
        self.assertIn('name = "xiao-starter"', init.read(self.root / "Cargo.toml"))
        self.assertFalse((self.root / ".env").exists())

    def test_default_name_sanitizes_folder_name(self):
        self.assertEqual(init.default_name(Path("my sensor.v2")), "my_sensor_v2")


if __name__ == "__main__":
    unittest.main()
