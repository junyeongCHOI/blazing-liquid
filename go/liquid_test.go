package liquid

import (
	"encoding/json"
	"fmt"
	"math"
	"os"
	"runtime"
	"strings"
	"sync"
	"testing"
	"time"
)

var now = time.Unix(1704067318, 0).UTC()

func render(t testing.TB, source string, data any, o *Options) string {
	t.Helper()
	tpl, err := Parse(source, nil)
	if err != nil {
		t.Fatal(err)
	}
	out, err := tpl.Render(data, o)
	if err != nil {
		t.Fatal(err)
	}
	return out
}

func expect(t testing.TB, got, want string) {
	t.Helper()
	if got != want {
		t.Errorf("got  %.300q\nwant %.300q", got, want)
	}
}

func load(t testing.TB, path string, v any) {
	b, err := os.ReadFile(path)
	if err != nil {
		t.Skip(err)
	}
	if err := json.Unmarshal(b, v); err != nil {
		t.Fatal(err)
	}
}

type testCase struct {
	Name, Template, Output string
	Partials               map[string]string
	Data                   map[string]any
}

func (c *testCase) parse(t testing.TB) *Template {
	p, err := NewPartials(c.Partials)
	if err != nil {
		t.Fatal(err)
	}
	tpl, err := Parse(c.Template, p)
	if err != nil {
		t.Fatal(err)
	}
	return tpl
}

func TestSharedCases(t *testing.T) {
	var cases []testCase
	load(t, "../tests/cases.json", &cases)
	for _, c := range cases {
		t.Run(c.Name, func(t *testing.T) {
			tpl := c.parse(t)
			for range 2 { // the first render leaves lookup hints behind
				out, err := tpl.Render(integers(c.Data), &Options{Now: now})
				if err != nil {
					t.Fatal(err)
				}
				expect(t, out, c.Output)
			}
		})
	}
}

func TestVariables(t *testing.T) {
	var cases [][2]any
	load(t, "../tests/variables.json", &cases)
	for _, c := range cases {
		tpl, err := Parse(c[0].(string), nil)
		if err != nil {
			t.Fatal(err)
		}
		expect(t, fmt.Sprint(tpl.Variables()), fmt.Sprint(c[1]))
	}
}

// integers undoes encoding/json's conversion of all numbers to float64.
func integers(v any) any {
	switch v := v.(type) {
	case float64:
		if v == math.Trunc(v) {
			return int(v)
		}
	case []any:
		for i := range v {
			v[i] = integers(v[i])
		}
	case map[string]any:
		for k := range v {
			v[k] = integers(v[k])
		}
	}
	return v
}

type base struct{ ID uint64 }
type money int

func (m money) Liquid() any { return map[string]any{"amount": int(m)} }

type product struct {
	base
	Title   string `json:"title,omitempty"`
	Renamed string `json:"x" liquid:"label"`
	Secret  string `json:"-"`
	private string
	Tags    []string          `json:"tags"`
	Next    *product          `json:"next"`
	Meta    map[string]string `json:"meta"`
	Price   money             `json:"price"`
	At      time.Time         `json:"at"`
	Rate    float32           `json:"rate"`
	N       json.Number       `json:"n"`
	Raw     []byte            `json:"raw"`
}

func TestGoValues(t *testing.T) {
	p := &product{base{math.MaxUint64}, "Hat", "L", "s", "p", []string{"a", "b"}, &product{Title: "Next"}, map[string]string{"z": "1", "a": "2"}, 5, now, 0.1, "12", []byte("raw")}
	data := map[string]any{"p": p, "ps": []product{*p}, "m": map[int]string{2: "two", 1: "one"}, "bad": "a\xffb", "f": func() {}}
	expect(t, render(t, "{{ p.ID }} {{ p.title }} {{ p.label }}{{ p.x }}{{ p.Secret }}{{ p.private }} {{ p.tags | join: '+' }} {{ p.next.title }}{{ p.next.next.title }}", data, nil),
		"18446744073709551615 Hat L a+b Next")
	expect(t, render(t, "{{ p.meta }} {{ p.meta.a }} {{ p.price.amount }} {{ p.at | date: '%Y' }} {{ p.rate }} {{ p.n | plus: 1 }} {{ p.raw }}", data, nil),
		`{"a"=>"2", "z"=>"1"} 2 5 2024 0.1 13 raw`)
	expect(t, render(t, "{{ ps[0].title }} {{ ps | map: 'title' }} {{ m[2] }} {{ m }} {{ bad }}{{ f }}", data, nil), "Hat Hat two {1=>\"one\", 2=>\"two\"} a\ufffdb")
	expect(t, render(t, "{{ title }} {{ next.title }}", p, nil), "Hat Next")
	expect(t, render(t, "{{ x }}ok", nil, nil), "ok")
	long := strings.Repeat("가", 50000)
	expect(t, render(t, "{{ s }}{{ s }}", map[string]any{"s": long}, nil), long+long)
}

func TestLargeAndUnorderedMaps(t *testing.T) {
	m, typed, want := map[string]any{}, map[string]int{}, ""
	for i := range 1000 {
		m[fmt.Sprintf("k%04d", i)] = i
		typed[fmt.Sprintf("k%04d", i)] = i
		want += fmt.Sprint(i, " ")
	}
	data := map[string]any{"m": m, "typed": typed, "k": "k0500"}
	expect(t, render(t, "{{ m.k0007 }} {{ m[k] }} {{ m.none }}| {{ typed.k0007 }} {{ typed.none }}|{{ m.size }}", data, nil), "7 500 | 7 |1000")
	expect(t, render(t, "{{ m.k0007 }}{% for x in m %}{{ x[1] }} {% endfor %}{{ m.k0008 }}", data, nil), "7"+want+"8")
	small := map[string]any{"s": map[string]any{"c": 3, "a": 1, "b": 2}}
	expect(t, render(t, "{{ s.c }}{{ s }}{{ s.a }}{{ s.b }}{{ s.c }}", small, nil), `3{"a"=>1, "b"=>2, "c"=>3}123`)
}

type broken struct{}

func (broken) Liquid() any { panic("mine") }

func TestErrors(t *testing.T) {
	if _, err := Parse("{% if %}", nil); err == nil || !strings.Contains(err.Error(), "syntax error (line 1)") {
		t.Error(err)
	}
	if _, err := NewPartials(map[string]string{"a": "{{"}); err == nil || !strings.Contains(err.Error(), "(a line 1)") {
		t.Error(err)
	}
	tpl, _ := Parse("{{ 1 | divided_by: 0 }}", nil)
	if _, err := tpl.Render(nil, &Options{Strict: true}); err == nil || !strings.Contains(err.Error(), "divided by 0") {
		t.Error(err)
	}
	loop := map[string]any{}
	loop["self"] = []any{loop, loop, loop}
	tpl, _ = Parse("{{ self }}", nil)
	if _, err := tpl.Render(loop, nil); err != errDepth {
		t.Error(err)
	}
	expect(t, render(t, "{{ loop.self[1].self[2].self.size }}", map[string]any{"loop": loop}, nil), "3")
	if _, err := tpl.Render(5, nil); err == nil {
		t.Error("data must be a container")
	}
	func() {
		defer func() {
			if p := recover(); p != "mine" {
				t.Error(p)
			}
		}()
		render(t, "{{ x }}", map[string]any{"x": broken{}}, nil)
	}()
	source := "{% for i in (1..100) %}xxxxxxxxxx{% endfor %}"
	expect(t, render(t, source, nil, &Options{Limits: Limits{RenderLength: 100}}), "Liquid error: Memory limits exceeded")
	expect(t, render(t, source, nil, &Options{Limits: Limits{RenderLength: 1000}}), strings.Repeat("x", 1000))
}

func TestConcurrentAndDeep(t *testing.T) {
	p, err := NewPartials(map[string]string{"p": strings.Repeat("{% if true %}", 99) + "{% render 'p' %}" + strings.Repeat("{% endif %}", 99)})
	if err != nil {
		t.Fatal(err)
	}
	deep, _ := Parse("{% render 'p' %}", p)
	shared, _ := Parse("{% for x in l %}{{ x.v }}{{ x.w }}{% endfor %}", nil)
	var wg sync.WaitGroup
	for i := range 32 {
		wg.Add(1)
		go func() {
			defer wg.Done()
			if out, _ := deep.Render(nil, nil); !strings.Contains(out, "too deep") {
				t.Errorf("%.100q", out)
			}
			for j := range 200 {
				out, _ := shared.Render(map[string]any{"l": []any{map[string]any{"v": i, "w": j}}}, nil)
				expect(t, out, fmt.Sprintf("%d%d", i, j))
			}
			runtime.GC()
		}()
	}
	wg.Wait()
}

func TestKeysOfAllTypes(t *testing.T) {
	m := map[any]any{true: 0, 1.5: 0, uint64(math.MaxUint64): 0}
	for i := range 40 {
		m[i], m[fmt.Sprint("k", i)] = i, i
	}
	want := render(t, "{{ m }}", map[string]any{"m": m}, nil)
	for range 500 {
		expect(t, render(t, "{{ m }}", map[string]any{"m": m}, nil), want)
	}
}

// changing calls f when it is converted.
type changing struct{ f func() }

func (c changing) Liquid() any { c.f(); return 1 }

func TestDataThatChangesWhileRendering(t *testing.T) {
	for range 20 {
		grow, shrink := map[string]any{}, map[string]any{}
		grow["a"] = changing{func() {
			for i := range 3000 {
				grow[fmt.Sprint("new", i)] = strings.Repeat("x", 50)
			}
		}}
		shrink["a"] = changing{func() { clear(shrink) }}
		shrink["b"], shrink["c"] = 2, 3
		typed := map[int]changing{}
		typed[1] = changing{func() {
			for i := range 3000 {
				typed[i+2] = changing{func() {}}
			}
		}}
		list := []any{nil, 2, 3}
		list[0] = changing{func() { list = list[:1] }}
		for _, v := range []any{grow, shrink, typed, &list} {
			render(t, "{{ v }}", map[string]any{"v": v}, nil)
		}
	}
	expect(t, render(t, "ok", nil, nil), "ok")
}

func TestMemoryIsReturned(t *testing.T) {
	big := map[string]any{"s": strings.Repeat("x", 100_000)}
	for i := range 100 {
		big[fmt.Sprint("k", i)] = i
	}
	s := acquire()
	defer s.release()
	tpl, _ := Parse("{% for i in (1..1000) %}{% if m.s == '' %}{% endif %}{% endfor %}{{ m.s | size }}{{ m.k7 }}{{ m.k7 }}", nil)
	out, err := s.render(tpl, map[string]any{"m": big}, nil)
	if err != nil {
		t.Fatal(err)
	}
	expect(t, string(out), "10000077")
	loop, _ := Parse("{% for i in (1..100) %}{{ m.s }}{% endfor %}", nil)
	if out, err := loop.Render(map[string]any{"m": big}, nil); err != nil || len(out) != 10_000_000 {
		t.Error(len(out), err)
	}
	mu.Lock()
	defer mu.Unlock()
	for _, s := range idle {
		if n := s.memory().len; n > 1<<19 {
			t.Error("kept", n)
		}
	}
}

func TestAssignDoesNotLoad(t *testing.T) {
	a := map[string]any{"name": "n"}
	a["self"] = a
	o := &Options{Limits: Limits{AssignScore: 100}}
	expect(t, render(t, "{% assign p = a %}{{ p.name }}", map[string]any{"a": a}, o), "n")
}

func BenchmarkSpec(b *testing.B) {
	var cases []testCase
	load(b, os.Getenv("LIQUID_CASES"), &cases)
	for i, c := range cases {
		tpl, data := c.parse(b), integers(c.Data)
		b.Run(fmt.Sprint("render/", i), func(b *testing.B) {
			var buf []byte
			for b.Loop() {
				buf, _ = tpl.Append(buf[:0], data, &Options{Now: now})
			}
		})
	}
}
