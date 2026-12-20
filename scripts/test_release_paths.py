import unittest

from check_release_paths import contains_profile


class ReleasePathTests(unittest.TestCase):
    def test_private_paths(self):
        for path in [r"C:\Users\Build User\.cargo\registry", r"D:\USERS\BUILDU~1\CARGO~1\src", "C:/Users/dev/project", "/home/dev/source"]:
            for encoding in ["utf-8", "utf-16le"]:
                for offset in [0, 1]:
                    with self.subTest(path=path, encoding=encoding, offset=offset):
                        self.assertTrue(contains_profile(bytes(offset) + path.encode(encoding)))

    def test_remapped_paths(self):
        self.assertFalse(contains_profile(b"/build/src/main.rs\0https://github.com/yeridq/ye"))


if __name__ == "__main__":
    unittest.main()
