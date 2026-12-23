// Package liquid renders Liquid templates.
//
// Data may be any mix of maps, slices, structs and basic values; only the parts that a template
// uses are converted. Struct fields go by their `liquid` or `json` tag, or else by their name.
// Values with a Liquid() any method are replaced by its result, and encoding.TextMarshaler, as
// implemented by time.Time and most decimal and UUID types, by its text.
package liquid

// #include "liquid.h"
// #cgo noescape bl_reserve
// #cgo nocallback bl_reserve
// #cgo noescape bl_reset
// #cgo nocallback bl_reset
// #cgo noescape bl_parse
// #cgo nocallback bl_parse
// #cgo noescape bl_partials_add
// #cgo nocallback bl_partials_add
// #cgo noescape bl_variables
// #cgo nocallback bl_variables
// #cgo noescape bl_render
// int32_t blazingLiquidAsk(uintptr_t, uint32_t, char *, size_t, void *);
// static bl_ctx *new_ctx(uintptr_t user) { return bl_new((bl_ask)blazingLiquidAsk, user); }
import "C"

import (
	"encoding/binary"
	"errors"
	"math"
	"runtime"
	"strings"
	"sync"
	"time"
	"unsafe"
)

// Error is a syntax or render error.
type Error string

func (e Error) Error() string { return string(e) }

// Partials are precompiled templates for {% render %} and {% include %}. They are safe for
// concurrent use and can be shared between templates.
type Partials struct{ c *C.bl_partials }

// NewPartials compiles sources, which are given by name.
func NewPartials(sources map[string]string) (*Partials, error) {
	p := &Partials{C.bl_partials_new()}
	runtime.AddCleanup(p, func(c *C.bl_partials) { C.bl_partials_drop(c) }, p.c)
	s := acquire()
	defer s.release()
	for name, source := range sources {
		name, source = valid(name), valid(source)
		if C.bl_partials_add(s.c, p.c, chars(name), C.size_t(len(name)), chars(source), C.size_t(len(source))) != 0 {
			return nil, Error(s.result())
		}
	}
	return p, nil
}

// Template is a compiled template. It is safe for concurrent use.
type Template struct {
	c        *C.bl_template
	partials *Partials
}

// Parse compiles source. The partials may be nil.
func Parse(source string, partials *Partials) (*Template, error) {
	s := acquire()
	defer s.release()
	source = valid(source)
	c := C.bl_parse(s.c, chars(source), C.size_t(len(source)))
	if c == nil {
		return nil, Error(s.result())
	}
	t := &Template{c, partials}
	runtime.AddCleanup(t, func(c *C.bl_template) { C.bl_template_drop(c) }, c)
	return t, nil
}

// Variables returns the names of the variables that the template may read from its data, each once,
// in order of appearance. Those it always sets before it reads them are left out, and partials are
// not looked into. The name self stands for any variable, as in {{ self[name] }}.
func (t *Template) Variables() []string {
	s := acquire()
	defer s.release()
	C.bl_variables(s.c, t.c)
	runtime.KeepAlive(t)
	var names []string
	for b := s.result(); len(b) > 0; {
		n := 4 + int(binary.LittleEndian.Uint32(b))
		names = append(names, string(b[4:n]))
		b = b[n:]
	}
	return names
}

// Limits abort a render that exceeds them. Zero means unlimited.
type Limits struct {
	RenderLength, RenderScore, AssignScore, CumulativeRenderScore, CumulativeAssignScore uint64
	// What filters may read and return during the whole render: bytes of text and items of arrays.
	FilterScore uint64
}

// Options for a render. The zero value is ready to use.
type Options struct {
	// Strict returns the first render error instead of writing it into the output.
	Strict bool
	// Now is used by 'now' | date, and its location for all dates. The default is the current
	// time in UTC.
	Now    time.Time
	Limits Limits
}

// Render renders with data, a map or struct. The options may be nil.
func (t *Template) Render(data any, o *Options) (string, error) {
	s := acquire()
	defer s.release()
	out, err := s.render(t, data, o)
	return string(out), err
}

// Append renders like Render and appends the output to dst.
func (t *Template) Append(dst []byte, data any, o *Options) ([]byte, error) {
	s := acquire()
	defer s.release()
	out, err := s.render(t, data, o)
	return append(dst, out...), err
}

func (s *session) render(t *Template, data any, o *Options) ([]byte, error) {
	if o == nil {
		o = &Options{}
	}
	now := o.Now
	if now.IsZero() {
		now = time.Now().UTC()
	}
	_, offset := now.Zone()
	strict := C.int32_t(0)
	if o.Strict {
		strict = 1
	}
	var limits *C.bl_limits
	if o.Limits != (Limits{}) {
		l := [6]uint64{o.Limits.RenderLength, o.Limits.RenderScore, o.Limits.AssignScore, o.Limits.CumulativeRenderScore, o.Limits.CumulativeAssignScore, o.Limits.FilterScore}
		for i := range l {
			if l[i] == 0 {
				l[i] = math.MaxUint64
			}
		}
		limits = (*C.bl_limits)(unsafe.Pointer(&l))
	}
	var partials *C.bl_partials
	if t.partials != nil {
		partials = t.partials.c
	}
	s.objects = append(s.objects, object{data, 0})
	failed := C.bl_render(s.c, t.c, partials, strict, C.double(now.Unix()), C.int32_t(offset), limits)
	runtime.KeepAlive(t)
	if s.panicked != nil {
		panic(s.panicked)
	}
	if s.err != nil {
		return nil, s.err
	}
	if failed != 0 {
		return nil, Error(s.result())
	}
	return s.result(), nil
}

// A session is the state of one call. Sessions are reused, and known to C by their number.
type session struct {
	c        *C.bl_ctx
	id       int
	objects  []object // containers that C knows by their index
	err      error
	panicked any
}
type object struct {
	v     any
	depth int // number of containers it was converted together with
}

// The visible part of bl_ctx.
type memory struct {
	ptr      *byte
	len      int
	cur, end unsafe.Pointer
}

var (
	mu       sync.RWMutex
	sessions []*session
	idle     []*session
)

func acquire() *session {
	mu.Lock()
	defer mu.Unlock()
	if n := len(idle); n > 0 {
		s := idle[n-1]
		idle = idle[:n-1]
		return s
	}
	s := &session{id: len(sessions)}
	s.c = C.new_ctx(C.uintptr_t(s.id))
	sessions = append(sessions, s)
	return s
}

func (s *session) release() {
	clear(s.objects)
	s.objects, s.err, s.panicked = s.objects[:0], nil, nil
	if cap(s.objects) > 1<<16 {
		s.objects = nil
	}
	if s.memory().len > 1<<19 { // its buffer may have twice the size
		C.bl_reset(s.c)
	}
	mu.Lock()
	idle = append(idle, s)
	mu.Unlock()
}

func (s *session) memory() *memory { return (*memory)(unsafe.Pointer(s.c)) }

// result is the output or error message, valid until the session is used again.
func (s *session) result() []byte { return unsafe.Slice(s.memory().ptr, s.memory().len) }

func chars(s string) *C.char { return (*C.char)(unsafe.Pointer(unsafe.StringData(s))) }

func valid(s string) string { return strings.ToValidUTF8(s, "\uFFFD") }

var errDepth = errors.New("liquid: data is nested too deeply or contains a cycle")
