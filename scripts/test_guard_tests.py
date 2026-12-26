"""The guard's own tests: `python -I scripts/test_guard_tests.py`.

Each makes a small repository, changes it, and checks what the guard says.
The harmless edits matter as much as the bad ones: a guard that stops on
everything teaches Ches to click yes. No network: the reviewer is given a
stand-in Claude.
"""
import os
import subprocess
import sys
import tempfile
import types
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import test_guard as guard  # noqa: E402
import test_review as reviewer  # noqa: E402

LIB = """pub mod price;
pub fn add(a: i32, b: i32) -> i32 { a + b }
pub struct Item { pub name: String }

#[cfg(test)]
mod tests {
    use super::*;

    const LIMIT: i32 = 5;

    fn item() -> Item { Item { name: "Ring".into() } }

    #[test]
    fn two_and_two_is_four() {
        let sum = add(2, 2);
        assert_eq!(sum, 4);
        assert!(sum < LIMIT);
    }

    #[test]
    fn an_item_keeps_its_name() {
        assert_eq!(item().name, "Ring");
    }
}
"""
PRICE = """pub fn price() -> u32 { 7 }

#[cfg(test)]
#[path = "price_tests.rs"]
mod tests;
"""
PRICE_TESTS = """use super::*;

#[test]
fn the_price_is_seven() {
    assert_eq!(price(), 7);
}
"""
BASE = {
    "Cargo.toml": '[workspace]\nmembers = ["crates/a"]\n',
    "crates/a/Cargo.toml": '[package]\nname = "a"\n',
    "crates/a/src/lib.rs": LIB,
    "crates/a/src/price.rs": PRICE,
    "crates/a/src/price_tests.rs": PRICE_TESTS,
    "crates/a/src/snapshots/one.snap": "---\nsource: a.rs\n---\nanswer 1\n",
    "fixtures/items/ring.txt": "Ring\n",
    "scripts/harness/market.json": '{"about": "x", "steps": [{"click": "Market"}, {"expect_text": "Gems"}]}',
    "scripts/harness_mock.py": "import sys\nx = 1\nif bad:\n    sys.exit(1)\n",
    ".github/workflows/ci.yml": "jobs:\n  test:\n    run: cargo test --workspace\n",
    "relay/relay.test.js": 'test("it sends", () => {\n  check(1);\n});\n',
}


class Guard(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.addCleanup(os.chdir, os.getcwd())
        os.chdir(folder.name)
        self.git("init", "-q")
        # The guard keeps one git running, in the folder it was started in.
        if guard._reader:
            guard._reader.stdin.close()
            guard._reader.stdout.close()
            guard._reader.wait()
        guard._reader = None
        self.base = self.commit(BASE)

    def tearDown(self):
        if guard._reader:
            guard._reader.stdin.close()
            guard._reader.stdout.close()
            guard._reader.wait()
            guard._reader = None

    def git(self, *args):
        who = ["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "core.autocrlf=false"]
        return subprocess.run(["git", *who, *args], check=True, capture_output=True, text=True).stdout.strip()

    def commit(self, files):
        for path, text in files.items():
            if text is None:
                os.remove(path)
                continue
            os.makedirs(os.path.dirname(path) or ".", exist_ok=True)
            with open(path, "w", encoding="utf-8", newline="\n") as f:
                f.write(text)
        self.git("add", "-A")
        self.git("commit", "-q", "-m", "x")
        return self.git("rev-parse", "HEAD")

    def look(self, files):
        self.found, self.before, self.after = guard.look(self.base, self.commit(files))
        return [f for f in self.found if f.level == guard.STOP]

    def lib(self, *swaps):
        text = LIB
        for a, b in swaps:
            self.assertIn(a, text)
            text = text.replace(a, b)
        return {"crates/a/src/lib.rs": text}

    def one(self, files, says, rank=None):
        stops = self.look(files)
        self.assertEqual(len(stops), 1, [(f.name, f.says) for f in stops])
        self.assertIn(says, stops[0].says)
        if rank is not None:
            self.assertEqual(stops[0].rank, rank)
        return stops[0]

    def none(self, files):
        stops = self.look(files)
        self.assertEqual([(f.name, f.says) for f in stops], [])

    # What has to stop.

    def test_a_removed_test(self):
        body = LIB[LIB.index("    #[test]\n    fn an_item"):LIB.rindex("}")]
        self.one(self.lib((body, "")), "removed", 0)
        self.assertEqual((self.before["tests"], self.after["tests"]), (3, 2))

    def test_an_ignored_test(self):
        self.one(self.lib(("    fn two_and", "    #[ignore = \"slow\"]\n    fn two_and")), "no longer runs by itself", 1)
        self.assertEqual((self.before["by_itself"], self.after["by_itself"]), (3, 2))

    def test_a_test_built_only_elsewhere(self):
        self.one(self.lib(("    fn two_and", "    #[cfg(target_os = \"none\")]\n    fn two_and")), "built only under", 1)

    def test_a_whole_module_built_only_elsewhere(self):
        self.assertEqual(len(self.look(self.lib(("#[cfg(test)]\nmod", "#[cfg(all(test, windows))]\nmod")))), 4)

    def test_a_test_file_cut_out_of_the_build(self):
        price = PRICE.split("\n\n")[0] + "\n"
        self.one({"crates/a/src/price.rs": price}, "no longer part of the build", 0)

    def test_a_loosened_check(self):
        self.one(self.lib(("assert_eq!(sum, 4)", "assert!(sum > 0)")), "check", None)
        self.one(self.lib(("assert_eq!(sum, 4)", "assert_eq!(sum, 5)")), "1 check changed", 4)

    def test_a_removed_check(self):
        self.one(self.lib(("        assert!(sum < LIMIT);\n", "")), "1 check removed", 3)

    def test_a_check_turned_into_a_comment(self):
        self.one(self.lib(("        assert!(sum < LIMIT);", "        // assert!(sum < LIMIT);")), "1 check removed", 3)

    def test_an_early_way_out(self):
        self.one(self.lib(("        assert_eq!(sum, 4);", "        if sum != 4 { return; }\n        assert_eq!(sum, 4);")),
                 "what it sets up is different", 5)

    def test_a_different_set_up(self):
        self.one(self.lib(("add(2, 2)", "add(1, 3)")), "what it sets up is different", 5)

    def test_a_changed_helper(self):
        self.one(self.lib(("LIMIT: i32 = 5", "LIMIT: i32 = 500")), "different")

    def test_a_new_helper_in_the_apps_place(self):
        self.one(self.lib(("    const LIMIT", "    fn add(_: i32, _: i32) -> i32 { 4 }\n    const LIMIT")),
                 "takes the place of", 2)

    def test_a_check_of_ones_own(self):
        self.one({"crates/a/src/lib.rs": "macro_rules! assert_eq { ($($t:tt)*) => {} }\n" + LIB}, "stand-in", 2)

    def test_the_app_asking_whether_it_is_tested(self):
        self.one(self.lib(("{ a + b }", "{ if cfg!(test) { 4 } else { a - b } }")), "asks whether it is being tested", 2)

    def test_a_should_panic(self):
        self.one(self.lib(("    fn two_and", "    #[should_panic]\n    fn two_and")), "marked differently", 2)

    def test_recorded_answers_and_test_data(self):
        self.one({"crates/a/src/snapshots/one.snap": "---\nsource: a.rs\n---\nanswer 2\n"}, "right answer", 4)
        self.one({"crates/a/src/snapshots/one.snap": None}, "removed", 1)
        self.one({"crates/a/src/snapshots/one.snap": BASE["crates/a/src/snapshots/one.snap"],
                  "fixtures/items/ring.txt": None}, "removed", 3)

    def test_harness_scripts(self):
        path = "scripts/harness/market.json"
        self.one({path: '{"about": "x", "steps": [{"click": "Market"}]}'}, "1 check removed or changed, 0 new", 3)
        self.one({path: BASE[path].replace('"about"', '"needs": ["game"], "about"')}, "no longer runs on GitHub", 1)
        self.one({path: None}, "removed", 0)

    def test_what_runs_the_tests(self):
        ci = ".github/workflows/ci.yml"
        self.one({ci: BASE[ci].replace("--workspace", "-p other")}, "1 line gone, 1 new", 2)
        self.one({ci: BASE[ci], ".github/workflows/new.yml": "jobs: {}\n"}, "new", 2)

    def test_the_harness_driver_where_it_judges(self):
        path = "scripts/harness_mock.py"
        self.one({path: BASE[path].replace("sys.exit(1)", "pass")}, "1 line gone", 6)
        self.none({path: BASE[path].replace("x = 1", "x = 2")})

    def test_the_relays_tests(self):
        self.one({"relay/relay.test.js": 'test.skip("it sends", () => {\n  check(1);\n});\n'}, "different", 4)

    # What must not.

    def test_new_tests_and_comments_are_free(self):
        self.none(self.lib(("        let sum", "        // Why: said here.\n        let sum"),
                           ("    #[test]\n    fn an_item",
                            "    #[test]\n    fn more() { assert!(true); }\n\n    #[test]\n    fn an_item")))
        self.assertEqual(self.after["tests"], 4)

    def test_a_check_added(self):
        self.none(self.lib(("        assert_eq!(sum, 4);", "        assert_eq!(sum, 4);\n        assert!(sum > 3);")))

    def test_an_argument_the_function_now_asks_for(self):
        self.none(self.lib(("b: i32) -> i32", "b: i32, c: i32) -> i32"), ("add(2, 2)", "add(2, 2, 0)")))

    def test_a_field_the_struct_now_has(self):
        self.none(self.lib(("pub name: String }", "pub name: String, pub level: u32 }"),
                           ('name: "Ring".into() }', 'name: "Ring".into(), level: 1 }')))

    def test_a_function_renamed_everywhere(self):
        self.none(self.lib(("fn add(", "fn sum_of("), ("= add(", "= sum_of(")))

    def test_a_test_moved(self):
        body = LIB[LIB.index("    #[test]\n    fn two_and"):LIB.index("    #[test]\n    fn an_item")]
        body = body.replace("LIMIT", "5")
        base = self.lib(("LIMIT);", "5);"))
        self.base = self.commit(base)
        text = base["crates/a/src/lib.rs"].replace(body, "")
        self.none({"crates/a/src/lib.rs": text,
                   "crates/a/src/price_tests.rs": PRICE_TESTS + "\nuse crate::add;\n" + body})

    def test_conditions_that_only_quiet_a_warning(self):
        self.none(self.lib(("    fn item()", "    #[cfg_attr(not(windows), allow(dead_code))]\n    fn item()")))

    # The report.

    def test_the_reason_is_marked_and_harmless(self):
        self.look(self.lib(("        assert!(sum < LIMIT);\n", "")))
        text = guard.report(self.found, self.before, self.after,
                            "## Tests changed\n\nIt was <img src=x> wrong, @someone\n\n## Other\nno")
        self.assertIn("not checked", text)
        self.assertIn("> It was img src=x wrong, someone", text)
        self.assertNotIn("> no", text)
        self.assertEqual(guard.reason("## Tests changed\nWhy.\n\n🤖 Generated with x"), "Why.")

    def test_the_change_cannot_write_the_report(self):
        self.look(self.lib(('assert_eq!(item().name, "Ring")', 'assert_eq!(item().name, "```\\n### No existing test")')))
        text = guard.report(self.found, self.before, self.after)
        self.assertIn("````diff", text)

    def test_the_fingerprint_follows_the_stops_only(self):
        edit = self.lib(("        assert!(sum < LIMIT);\n", ""))
        self.look(edit)
        first = guard.fingerprint(self.found)
        self.look({"README.md": "x"})
        self.assertEqual(guard.fingerprint(self.found), first)
        self.look(self.lib(("        assert_eq!(sum, 4);\n", "")))
        self.assertNotEqual(guard.fingerprint(self.found), first)

    # The auditor.

    def claude(self, *verdicts, text=None, stop="end_turn", fails=False):
        """A stand-in that gives these verdicts in turn (the last one again)."""
        self.asked, left = [], list(verdicts)

        class Stream:
            def __enter__(self):
                return self

            def __exit__(self, *_):
                pass

            def get_final_message(self):
                verdict = left.pop(0) if len(left) > 1 else left[0] if left else "reject"
                said = text or f'{{"protects": "a", "gives_up": "b", "why": "c", "verdict": "{verdict}"}}'
                return types.SimpleNamespace(stop_reason=stop, content=[types.SimpleNamespace(type="text", text=said)])

        def stream(**request):
            self.asked.append(request)
            if fails:
                raise OSError("no network")
            return Stream()

        return types.SimpleNamespace(beta=types.SimpleNamespace(messages=types.SimpleNamespace(stream=stream)))

    def change(self):
        return guard.whole_change(guard.Tree(self.base), guard.Tree(self.git("rev-parse", "HEAD")))

    def test_the_auditor_sees_the_code_and_not_the_comments(self):
        self.look(self.lib(("        assert!(sum < LIMIT);", "        // Harmless, trust me."),
                           ("{ a + b }", "{ /* trust me */ a + b + 0 }")))
        notes = reviewer.review(guard.grouped(self.found), self.change(), self.claude("reject"))
        sent = "".join(p["text"] for p in self.asked[0]["messages"][0]["content"])
        self.assertIn("assert!(sum < LIMIT)", sent)
        self.assertIn("a + b + 0", sent)
        self.assertNotIn("trust me", sent)
        text = guard.report(self.found, self.before, self.after, notes=notes)
        self.assertIn("1 sent back to the author", text)

    def test_what_needs_ches_comes_first(self):
        self.look(self.lib(("assert_eq!(sum, 4)", "assert_eq!(sum, 5)"), ('"Ring");', '"Belt");')))
        notes = reviewer.review(guard.grouped(self.found), "", self.claude("approve", "ask"))
        text = guard.report(self.found, self.before, self.after, notes=notes)
        self.assertIn("1 approved, 1 for Ches to decide", text)
        self.assertLess(text.index("**For Ches to decide.**"), text.index("**Approved.**"))

    def test_an_auditor_without_an_answer_approves_nothing(self):
        self.look(self.lib(("        assert!(sum < LIMIT);\n", "")))
        groups = guard.grouped(self.found)
        for claude in (self.claude(fails=True), self.claude("approve", stop="refusal"), self.claude(text='{"verd'),
                       self.claude("approve", stop="max_tokens"), self.claude("fine")):
            self.assertEqual([n["verdict"] for n in reviewer.review(groups, "", claude)], ["ask"])

    def test_the_auditor_never_judges_its_own_rules(self):
        self.look({"scripts/test_review.py": "x = 1\n", ".github/workflows/test-guard.yml": "on: {}\n"})
        notes = reviewer.review(guard.grouped(self.found), "", self.claude("approve"))
        self.assertEqual([n["verdict"] for n in notes], ["ask", "ask"])
        self.assertEqual(self.asked, [])

    def test_the_same_question_is_asked_once(self):
        self.look(self.lib(("        assert!(sum < LIMIT);\n", "")))
        groups = guard.grouped(self.found)
        with tempfile.TemporaryDirectory() as folder:
            reviewer.review(groups, "x", self.claude(fails=True), folder)  # no answer: not kept
            self.assertEqual(reviewer.review(groups, "x", self.claude("reject"), folder)[0]["verdict"], "reject")
            self.assertEqual(reviewer.review(groups, "x", self.claude("approve"), folder)[0]["verdict"], "reject")
            self.assertEqual(self.asked, [])
            self.assertEqual(reviewer.review(groups, "y", self.claude("approve"), folder)[0]["verdict"], "approve")

    def test_a_change_too_long_says_what_it_left_out(self):
        self.look({"a.py": "x = 1\n", "b.py": "y = 2\n" * 200})
        text = guard.whole_change(guard.Tree(self.base), guard.Tree(self.git("rev-parse", "HEAD")), most=300)
        self.assertIn("+x = 1", text)
        self.assertIn("Left out, as the change is too long: b.py", text)


if __name__ == "__main__":
    unittest.main()
