import unittest

from check_regressions import evaluate


def attempts():
    return [
        dict(family="status", task="changed", repeat=str(n), arm=arm, verdict="pass",
             elapsed_ms=100 if arm == "baseline" else 140, total=100, cost_usd=1, model_requests=2)
        for n in range(3) for arm in ("baseline", "ye")
    ]


class RegressionTests(unittest.TestCase):
    def test_sustained_slowdown(self):
        report = evaluate(attempts())
        self.assertEqual(report["regressions"], ["elapsed_ms"])
        self.assertEqual(report["policy"]["native"], ["status"])
        self.assertIsNone(report["ye"]["per_pass"]["repeated_lookups"])
        self.assertEqual(report["ye"]["per_pass"]["model_requests"], 2)

    def test_isolated_outlier_does_not_change_routes(self):
        rows = attempts()
        rows[1]["elapsed_ms"] = 900
        rows[3]["elapsed_ms"] = rows[5]["elapsed_ms"] = 90
        self.assertEqual(evaluate(rows)["policy"]["native"], [])
        self.assertEqual(evaluate(rows[:4])["policy"]["native"], [])

    def test_failures_count_toward_cost(self):
        rows = attempts()
        rows[1]["verdict"] = "wrong answer"
        report = evaluate(rows)
        self.assertEqual(report["ye"]["per_pass"]["cost_usd"], 1.5)
        self.assertEqual(report["ye"]["per_pass"]["total"], 150)
        self.assertIn("accuracy", report["regressions"])
        self.assertIn("cost_usd", report["regressions"])

    def test_reject_bad_or_incomplete_evidence(self):
        rows = attempts()
        for invalid in [[], rows[:-1], rows + rows, [dict(rows[0], total="NaN"), *rows[1:]]]:
            with self.assertRaises(ValueError):
                evaluate(invalid)

    def test_a_win_cannot_cancel_a_lost_answer(self):
        rows = attempts()
        for row in rows:
            row["elapsed_ms"] = 100
        rows[1]["verdict"] = rows[2]["verdict"] = "wrong answer"
        report = evaluate(rows)
        self.assertEqual(report["baseline"]["passes"], report["ye"]["passes"])
        self.assertEqual(report["regressions"], ["accuracy"])
        self.assertEqual(report["lost_cases"], [dict(family="status", task="changed", repeat="0")])
        self.assertEqual(report["policy"]["native"], ["status"])

    def test_no_regression(self):
        rows = attempts()
        for row in rows:
            row["elapsed_ms"] = 100
        self.assertFalse(evaluate(rows)["regressions"])
        rows[1]["lost_diagnostics"] = 1
        self.assertIn("lost_diagnostics", evaluate(rows)["regressions"])


if __name__ == "__main__":
    unittest.main()
