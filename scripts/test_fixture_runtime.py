import unittest
from scripts.fixture_runtime import canonical, equal, strip_state


class FixtureRuntimeTests(unittest.TestCase):
    def test_jcs_numbers_and_utf16_order(self):
        self.assertEqual(canonical({"😀": 1, "\ue000": 2, "a": [3.0, 1e20, 1e-6, 1e-7]}), '{"a":[3,100000000000000000000,0.000001,1e-7],"😀":1,"\ue000":2}')
        self.assertEqual(canonical([0.1, 0.001, 10.01]), "[0.1,0.001,10.01]")
        self.assertEqual(canonical([1e21, -0.0, "\x00", "\x7f"]), '[1e+21,0,"\\u0000","\x7f"]')

    def test_only_step_state_is_opaque(self):
        self.assertEqual(strip_state({"state": {"anything": 1}}), {"state": "<state>"})
        self.assertEqual(strip_state({"state": "ok"}), {"state": "<state>"})
        actual = {"result": {"variables": [{"state": "ok"}]}}
        expected = {"result": {"variables": [{"state": "failed"}]}}
        with self.assertRaises(AssertionError):
            equal(actual, expected)


if __name__ == "__main__":
    unittest.main()
