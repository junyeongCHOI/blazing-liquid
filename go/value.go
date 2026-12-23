package liquid

// #include <stddef.h>
// #include <stdint.h>
// #include "liquid.h"
import "C"

import (
	"encoding"
	"encoding/json"
	"reflect"
	"strconv"
	"sync"
	"unicode/utf8"
	"unsafe"
)

// Tags and layout of a value; see Value in src/value.rs.
const (
	tagNil = iota + 1
	tagBool
	tagInt
	tagFloat
	tagString
	tagArray
	tagObject
	tagBig
	tagHost = 14
)

type head struct {
	tag, flag uint8
	n         uint32
}

const (
	size = 16
	// Levels of containers that may be converted at once, as {{ object }} does.
	maxDepth = 100
	// Maps up to this size are converted as a whole; larger ones are asked for each key.
	smallMap = 64
)

//export blazingLiquidAsk
func blazingLiquidAsk(user C.uintptr_t, id C.uint32_t, key *C.char, n C.size_t, out unsafe.Pointer) (kind C.int32_t) {
	mu.RLock()
	s := sessions[user]
	mu.RUnlock()
	kind = 1
	if s.err != nil || s.panicked != nil {
		return
	}
	// A panic must not unwind through Rust: it is raised again after the render.
	defer func() {
		if p := recover(); p != nil {
			s.panicked = p
		}
	}()
	o := s.objects[id]
	if key == nil {
		return s.whole(o.v, o.depth+1, out)
	}
	if v, found, ok := lookup(o.v, unsafe.String((*byte)(unsafe.Pointer(key)), int(n))); ok {
		if found {
			s.write(v, 0, out)
		}
		return 0
	}
	return s.whole(o.v, 0, out)
}

// lookup finds a key in a large map; ok is false for anything else.
func lookup(o any, key string) (v any, found, ok bool) {
	if m, is := o.(map[string]any); is {
		if len(m) <= smallMap {
			return nil, false, false
		}
		v, found = m[key]
		return v, found, true
	}
	r := reflect.ValueOf(o)
	if r.Kind() != reflect.Map || r.Len() <= smallMap || r.Type().Key().Kind() != reflect.String {
		return nil, false, false
	}
	e := r.MapIndex(reflect.ValueOf(key).Convert(r.Type().Key()))
	if !e.IsValid() {
		return nil, false, true
	}
	return e.Interface(), true, true
}

// reserve returns n bytes of memory that C releases after the render.
func (s *session) reserve(n int, align uintptr) unsafe.Pointer {
	m := s.memory()
	p := unsafe.Add(m.cur, -uintptr(m.cur)&(align-1))
	if m.cur == nil || uintptr(p)+uintptr(n) > uintptr(m.end) {
		p = C.bl_reserve(s.c, C.size_t(n))
	}
	m.cur = unsafe.Add(p, n)
	return p
}

func (s *session) text(v string, tag uint8, out unsafe.Pointer) {
	if !utf8.ValidString(v) {
		v = valid(v)
	}
	p := s.reserve(len(v), 1)
	copy(unsafe.Slice((*byte)(p), len(v)), v)
	put(out, tag, len(v), p)
}

func put(out unsafe.Pointer, tag uint8, n int, p unsafe.Pointer) {
	*(*head)(out) = head{tag: tag, n: uint32(n)}
	*(*unsafe.Pointer)(unsafe.Add(out, 8)) = p
}

func putInt(out unsafe.Pointer, v int64) {
	*(*head)(out) = head{tag: tagInt}
	*(*int64)(unsafe.Add(out, 8)) = v
}

func putFloat(out unsafe.Pointer, v float64) {
	*(*head)(out) = head{tag: tagFloat}
	*(*float64)(unsafe.Add(out, 8)) = v
}

func putBool(out unsafe.Pointer, v bool) {
	*(*head)(out) = head{tag: tagBool, flag: *(*uint8)(unsafe.Pointer(&v))}
}

// container writes a reference that C resolves by asking for it.
func (s *session) container(v any, array uint8, depth int, out unsafe.Pointer) {
	if depth > maxDepth {
		s.err = errDepth
		*(*head)(out) = head{tag: tagNil}
		return
	}
	*(*head)(out) = head{tag: tagHost, flag: array, n: uint32(len(s.objects))}
	*(*unsafe.Pointer)(unsafe.Add(out, 8)) = unsafe.Pointer(s.memory().ptr)
	s.objects = append(s.objects, object{v, depth})
}

// write converts v. Containers stay in Go until C asks for them; depth counts those around v.
func (s *session) write(v any, depth int, out unsafe.Pointer) {
	switch v := v.(type) {
	case nil:
		*(*head)(out) = head{tag: tagNil}
	case string:
		s.text(v, tagString, out)
	case bool:
		putBool(out, v)
	case int:
		putInt(out, int64(v))
	case int64:
		putInt(out, v)
	case float64:
		putFloat(out, v)
	case map[string]any:
		s.container(v, 0, depth, out)
	case []any:
		s.container(v, 1, depth, out)
	default:
		s.other(v, depth, out)
	}
}

func (s *session) other(v any, depth int, out unsafe.Pointer) {
	r := reflect.ValueOf(v)
	if k := r.Kind(); (k == reflect.Pointer || k == reflect.Map || k == reflect.Slice) && r.IsNil() {
		*(*head)(out) = head{tag: tagNil}
		return
	}
	switch v := v.(type) {
	case interface{ Liquid() any }:
		if depth > maxDepth {
			s.err = errDepth
			*(*head)(out) = head{tag: tagNil}
			return
		}
		s.write(v.Liquid(), depth+1, out)
		return
	case json.Number:
		if i, err := v.Int64(); err == nil {
			putInt(out, i)
		} else if f, err := v.Float64(); err == nil {
			putFloat(out, f)
		} else {
			s.text(string(v), tagString, out)
		}
		return
	case encoding.TextMarshaler:
		b, err := v.MarshalText()
		if err != nil {
			s.err = err
		}
		s.text(string(b), tagString, out)
		return
	}
	switch r.Kind() {
	case reflect.String:
		s.text(r.String(), tagString, out)
	case reflect.Bool:
		putBool(out, r.Bool())
	case reflect.Int, reflect.Int8, reflect.Int16, reflect.Int32, reflect.Int64:
		putInt(out, r.Int())
	case reflect.Uint, reflect.Uint8, reflect.Uint16, reflect.Uint32, reflect.Uint64, reflect.Uintptr:
		if u := r.Uint(); u>>63 == 0 {
			putInt(out, int64(u))
		} else {
			s.text(strconv.FormatUint(u, 10), tagBig, out)
		}
	case reflect.Float32:
		// The shortest decimal that means this float32, not its exact float64 value.
		f, _ := strconv.ParseFloat(strconv.FormatFloat(r.Float(), 'g', -1, 32), 64)
		putFloat(out, f)
	case reflect.Float64:
		putFloat(out, r.Float())
	case reflect.Pointer:
		s.write(r.Elem().Interface(), depth, out)
	case reflect.Slice, reflect.Array:
		if b, ok := v.([]byte); ok {
			s.text(string(b), tagString, out)
			return
		}
		s.container(v, 1, depth, out)
	case reflect.Map, reflect.Struct:
		s.container(v, 0, depth, out)
	default: // functions, channels
		*(*head)(out) = head{tag: tagNil}
	}
}

// whole converts one level of a container. It sets *out last: methods called meanwhile may panic.
// They may also change the container, so there is room for its first size only.
func (s *session) whole(o any, depth int, out unsafe.Pointer) C.int32_t {
	switch o := o.(type) {
	case nil:
		put(out, tagObject, 0, unsafe.Pointer(s.memory().ptr))
		return 1
	case map[string]any:
		n, room := 0, len(o)
		p := s.reserve(room*2*size, 8)
		for k, v := range o {
			if n == room {
				break
			}
			at := unsafe.Add(p, n*2*size)
			n++
			s.text(k, tagString, at)
			s.write(v, depth, unsafe.Add(at, size))
		}
		put(out, tagObject, n, p)
		return 2
	case []any:
		p := s.reserve(len(o)*size, 8)
		for i, v := range o {
			s.write(v, depth, unsafe.Add(p, i*size))
		}
		put(out, tagArray, len(o), p)
		return 1
	}
	r := reflect.ValueOf(o)
	for r.Kind() == reflect.Pointer && !r.IsNil() {
		r = r.Elem()
	}
	switch r.Kind() {
	case reflect.Slice, reflect.Array:
		n, room := 0, r.Len()
		p := s.reserve(room*size, 8)
		for ; n < room && n < r.Len(); n++ {
			s.write(r.Index(n).Interface(), depth, unsafe.Add(p, n*size))
		}
		put(out, tagArray, n, p)
		return 1
	case reflect.Map:
		n, room := 0, r.Len()
		p := s.reserve(room*2*size, 8)
		for i := r.MapRange(); n < room && i.Next(); n++ {
			at := unsafe.Add(p, n*2*size)
			s.write(i.Key().Interface(), depth, at)
			s.write(i.Value().Interface(), depth, unsafe.Add(at, size))
		}
		put(out, tagObject, n, p)
		return 2
	case reflect.Struct:
		fields := fieldsOf(r.Type())
		p := s.reserve(len(fields)*2*size, 8)
		at := p
		for _, f := range fields {
			s.text(f.name, tagString, at)
			if v, err := r.FieldByIndexErr(f.index); err == nil {
				s.write(v.Interface(), depth, unsafe.Add(at, size))
			} else { // inside a nil embedded pointer
				*(*head)(unsafe.Add(at, size)) = head{tag: tagNil}
			}
			at = unsafe.Add(at, 2*size)
		}
		put(out, tagObject, len(fields), p)
		return 1
	}
	s.err = Error("liquid: data must be a map or struct, not " + r.Kind().String())
	return 1
}

type field struct {
	name  string
	index []int
}

var structs sync.Map // reflect.Type -> []field

func fieldsOf(t reflect.Type) []field {
	if f, ok := structs.Load(t); ok {
		return f.([]field)
	}
	fields := []field{}
	for _, f := range reflect.VisibleFields(t) {
		name, tagged := f.Tag.Lookup("liquid")
		if !tagged {
			name = f.Tag.Get("json")
			for i, c := range name {
				if c == ',' {
					name = name[:i]
					break
				}
			}
		}
		if name == "-" || !f.IsExported() || f.Anonymous && name == "" {
			continue
		}
		if name == "" {
			name = f.Name
		}
		fields = append(fields, field{name, f.Index})
	}
	structs.Store(t, fields)
	return fields
}
