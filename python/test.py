import gc
import json
import pathlib
import sys
import threading
import unittest
from datetime import datetime
from decimal import Decimal

from blazing_liquid import LiquidError, Partials, Template

CASES = json.loads((pathlib.Path(__file__).parent.parent / "tests/cases.json").read_text("utf-8"))


def render(source, data=None, **options):
    return Template(source).render(data, **options)


class Tests(unittest.TestCase):
    def test_shared_cases(self):
        for c in CASES:
            with self.subTest(c["name"]):
                t = Template(c["template"], Partials(c.get("partials", {})))
                for _ in range(2):  # the first render leaves lookup hints behind
                    self.assertEqual(t.render(c["data"], now=1704067318), c["output"])

    def test_variables(self):
        for source, names in json.loads((pathlib.Path(__file__).parent.parent / "tests/variables.json").read_text("utf-8")):
            self.assertEqual(Template(source).variables(), names, source)
        self.assertRaises(TypeError, Template("").variables, 1)

    def test_python_values(self):
        class Money:
            def __liquid__(self):
                return {"amount": 5}

        data = {
            "big": 2**80, "small": -(2**63), "float": 1e300, "tuple": (1, 2), "decimal": Decimal("1.50"),
            "date": datetime(2024, 1, 2, 3, 4), "money": Money(), "alone": "\ud800!", "long": "가" * 5000,
            "keys": {1: "int", None: "none"},
        }  # fmt: skip
        self.assertEqual(render("{{ big }} {{ big | plus: 1 }} {{ small }}", data), f"{2**80} {2**80 + 1} {-2**63}")
        self.assertEqual(render("{{ tuple | join: '-' }} {{ tuple[-1] }} {{ decimal | times: 2 }}", data), "1-2 2 3.0")
        self.assertEqual(render("{{ date }} {{ date | date: '%H:%M' }}", data), "2024-01-02 03:04:00 03:04")
        self.assertEqual(render("{{ money.amount }} {{ alone }} {{ long.size }}", data), "5 ?! 5000")
        self.assertEqual(render("{{ keys[1] }} {{ keys }}", data), 'int {1=>"int", nil=>"none"}')
        self.assertEqual(render("{{ long }}{{ long }}", data), data["long"] * 2)

    def test_errors(self):
        with self.assertRaisesRegex(LiquidError, r"syntax error \(line 1\)"):
            Template("{% if %}")
        with self.assertRaisesRegex(LiquidError, r"\(a line 1\)"):
            Partials({"a": "{{"})
        with self.assertRaisesRegex(LiquidError, "divided by 0"):
            render("{{ 1 | divided_by: 0 }}", strict=True)
        for bad in [lambda: Template(1), lambda: Template("", 1), lambda: Partials(1), lambda: Partials({1: ""}),
                    lambda: render("", []), lambda: render("", nope=1)]:  # fmt: skip
            self.assertRaises(TypeError, bad)

        class Broken:
            def __str__(self):
                raise ZeroDivisionError

        self.assertRaises(ZeroDivisionError, render, "{{ x }}{{ y }}", {"x": Broken(), "y": Broken()})
        loop = {}
        loop["self"] = [loop, loop, loop]
        with self.assertRaisesRegex(LiquidError, "cycle"):
            render("{{ loop }}", {"loop": loop})
        self.assertEqual(render("{{ loop.self[1].self[2].self.size }}", {"loop": loop}), "3")
        self.assertEqual(render("ok"), "ok")

    def test_limits(self):
        source = "{% for i in (1..100) %}xxxxxxxxxx{% endfor %}"
        self.assertIn("Memory limits exceeded", render(source, limits={"render_length": 100}))
        self.assertEqual(len(render(source, limits={"render_length": 1000})), 1000)

    def test_limits_do_not_load_what_is_only_assigned(self):
        a = {"name": "n"}
        a["self"] = a
        self.assertEqual(render("{% assign p = a %}{{ p.name }}", {"a": a}, limits={"assign_score": 100}), "n")

    def test_now(self):
        year = str(datetime.now().year)
        self.assertEqual(render("{{ 'now' | date: '%Y' }}", now=None), year)
        self.assertEqual(render("{{ 'now' | date: '%Y' }}"), year)
        self.assertEqual(render("{{ 'now' | date: '%Y' }}", now=0), "1970")
        self.assertRaises(TypeError, render, "", now="x")

    def test_float_subclasses(self):
        class F(float):
            pass

        data = {"v": F(1.5), "l": [F(10.0), F(9.0)]}
        self.assertEqual(render("{% if v > 1 %}{{ v }}{% endif %} {{ l | sort | join: ' ' }}", data), "1.5 9.0 10.0")

    def test_more_names_than_are_remembered(self):
        t = Template("{{ a | map: k }}{{ a[0][k] }}")
        for i in range(1000):
            self.assertEqual(t.render({"a": [{f"k{i}": i}], "k": f"k{i}"}), f"{i}{i}")
        names = [f"p{i}" for i in range(70000)] + ["n" * 300]
        source = "".join("{{ o.%s }}" % n for n in names)
        self.assertEqual(render(source, {"o": {n: i % 10 for i, n in enumerate(names)}}), "".join(str(i % 10) for i in range(70001)))

    def test_data_that_changes_while_rendering(self):
        inner = Template("{{ v }}")

        class Hostile:
            def __str__(self):
                data.clear()
                items.clear()
                mapping.clear()
                gc.collect()
                return inner.render({"v": "z" * 100})

        items = ["a" * 100, Hostile(), "b" * 100]
        mapping = {"k" * 100: "v" * 100, "x": Hostile(), "y" * 100: "w" * 100}
        data = {"s": "s" * 100, "items": items, "mapping": mapping}
        source = "{% assign s = s %}{% assign i = items %}{{ mapping }}{{ i }}{{ s }}{{ items }}"
        self.assertTrue(render(source, data).endswith("s" * 100))

    def test_no_leaks(self):
        value = "x" * 100
        data = {"a": value, "l": [value] * 3, "o": {value: value}}
        before = sys.getrefcount(value), sys.getrefcount(data["l"]), sys.getrefcount(Partials)
        for _ in range(100):
            Template("{{ a }}{{ l }}{{ o }}{% for x in l %}{{ x }}{% endfor %}", Partials({"p": "x"})).render(data)
        gc.collect()
        self.assertEqual(before, (sys.getrefcount(value), sys.getrefcount(data["l"]), sys.getrefcount(Partials)))

    def test_threads_and_deep_nesting(self):
        p = Partials({"p": "{% if true %}" * 99 + "{% render 'p' %}" + "{% endif %}" * 99})
        t, results = Template("{% render 'p' %}", p), []
        threads = [threading.Thread(target=lambda: results.append(t.render())) for _ in range(8)]
        [x.start() for x in threads]
        [x.join() for x in threads]
        self.assertEqual(len(results), 8)
        self.assertTrue(all("too deep" in r for r in results))


if __name__ == "__main__":
    unittest.main()
