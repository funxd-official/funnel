// Package pm is what a Funnel script works with. It follows Postman's pm
// object: Environment, Variables, Request, Response and Test.
package pm

import (
	"crypto/rand"
	"encoding/json"
	"fmt"
	"os"
	"reflect"
	"regexp"
	"runtime"
	"strconv"
	"strings"
	"time"
)

type header struct {
	Key   string `json:"key"`
	Value string `json:"value"`
}

type assignment struct {
	Name  string `json:"name"`
	Value string `json:"value"`
}

type testResult struct {
	Name  string  `json:"name"`
	Error *string `json:"error"`
}

type wireRequest struct {
	Method  string   `json:"method"`
	URL     string   `json:"url"`
	Headers []header `json:"headers"`
	Body    string   `json:"body"`
}

type input struct {
	Name      string            `json:"name"`
	Variables map[string]string `json:"variables"`
	Request   wireRequest       `json:"request"`
	Response  *struct {
		Code    int      `json:"code"`
		Status  string   `json:"status"`
		Headers []header `json:"headers"`
		Body    string   `json:"body"`
		TimeMs  float64  `json:"time_ms"`
	} `json:"response"`
}

type output struct {
	Error       string       `json:"error"`
	Environment []assignment `json:"environment"`
	Variables   []assignment `json:"variables"`
	Request     wireRequest  `json:"request"`
	Tests       []testResult `json:"tests"`
}

var (
	values = map[string]string{}
	result = output{Environment: []assignment{}, Variables: []assignment{}, Tests: []testResult{}}
	source string
)

// Scope reads and writes variables.
type Scope struct{ log *[]assignment }

// Environment is the active environment. What a script sets here is saved.
var Environment = &Scope{&result.Environment}

// Variables lasts for this send only.
var Variables = &Scope{&result.Variables}

// Get returns a variable's value, or "" when it has none.
func (s *Scope) Get(name string) string { return values[name] }

// Has tells whether a variable has a value.
func (s *Scope) Has(name string) bool { return values[name] != "" }

// Set gives a variable a value. Anything but text is written as JSON would.
func (s *Scope) Set(name string, value any) {
	text := toText(value)
	values[name] = text
	*s.log = append(*s.log, assignment{name, text})
}

// Unset empties a variable.
func (s *Scope) Unset(name string) { s.Set(name, "") }

var marker = regexp.MustCompile(`\{\{\s*([^{}]+?)\s*\}\}`)

// ReplaceIn fills in the {{variables}} of a text, {{$guid}} and the like
// included. Unknown ones stay as they are.
func (s *Scope) ReplaceIn(text string) string {
	return marker.ReplaceAllStringFunc(text, func(m string) string {
		name := marker.FindStringSubmatch(m)[1]
		if v := values[name]; v != "" {
			return v
		}
		switch name {
		case "$guid", "$randomUUID":
			return UUID()
		case "$timestamp":
			return strconv.FormatInt(time.Now().Unix(), 10)
		case "$isoTimestamp":
			return time.Now().UTC().Format("2006-01-02T15:04:05.000Z")
		case "$randomInt":
			var b [2]byte
			_, _ = rand.Read(b[:])
			return strconv.Itoa((int(b[0])<<8 | int(b[1])) % 1001)
		}
		return m
	})
}

// HeaderList is a list of headers (gRPC: metadata). Names ignore case.
type HeaderList struct{ list []header }

// Get returns the first header of that name, or "".
func (h *HeaderList) Get(name string) string {
	for _, x := range h.list {
		if strings.EqualFold(x.Key, name) {
			return x.Value
		}
	}
	return ""
}

// Has tells whether there is a header of that name.
func (h *HeaderList) Has(name string) bool {
	for _, x := range h.list {
		if strings.EqualFold(x.Key, name) {
			return true
		}
	}
	return false
}

// Add adds a header, next to others of the same name.
func (h *HeaderList) Add(name string, value any) {
	h.list = append(h.list, header{name, toText(value)})
}

// Remove drops every header of that name.
func (h *HeaderList) Remove(name string) {
	kept := []header{}
	for _, x := range h.list {
		if !strings.EqualFold(x.Key, name) {
			kept = append(kept, x)
		}
	}
	h.list = kept
}

// Upsert replaces the header of that name, or adds it.
func (h *HeaderList) Upsert(name string, value any) {
	h.Remove(name)
	h.Add(name, value)
}

// RequestInfo is the request. A pre-request script sees it as written, with
// its {{variables}}, and may change it for this send; a post-response script
// sees what was sent. gRPC: URL is the address, Headers the metadata and
// Body the JSON message.
type RequestInfo struct {
	Name    string
	Method  string
	URL     string
	Headers HeaderList
	Body    string
}

// Request is the request being sent.
var Request = &RequestInfo{}

// ResponseInfo is the answer. JSON bodies are pretty-printed.
type ResponseInfo struct {
	Code    int    // 200, or the gRPC status code
	Status  string // "200 OK", or the gRPC status name
	Headers HeaderList
	Body    string
	Time    time.Duration
}

// Response is empty in a pre-request script.
var Response = &ResponseInfo{}

// Text is the body as text.
func (r *ResponseInfo) Text() string { return r.Body }

// JSON reads the body into a pointer to a struct, a map and so on.
func (r *ResponseInfo) JSON(into any) error { return json.Unmarshal([]byte(r.Body), into) }

// Get returns the value at a path of the JSON body, such as
// "data.items[0].id", as text; "" when there is none.
func (r *ResponseInfo) Get(path string) string {
	d := json.NewDecoder(strings.NewReader(r.Body))
	d.UseNumber()
	var v any
	if d.Decode(&v) != nil {
		return ""
	}
	path = strings.NewReplacer("[", ".", "]", "").Replace(path)
	for _, key := range strings.Split(path, ".") {
		if key == "" || key == "$" {
			continue
		}
		switch x := v.(type) {
		case map[string]any:
			found, ok := x[key]
			if !ok {
				return ""
			}
			v = found
		case []any:
			i, err := strconv.Atoi(key)
			if err != nil || i < 0 || i >= len(x) {
				return ""
			}
			v = x[i]
		default:
			return ""
		}
	}
	return toText(v)
}

// UUID returns a new random UUID (v4).
func UUID() string {
	var b [16]byte
	if _, err := rand.Read(b[:]); err != nil {
		panic(err)
	}
	b[6] = b[6]&0x0f | 0x40
	b[8] = b[8]&0x3f | 0x80
	return fmt.Sprintf("%x-%x-%x-%x-%x", b[0:4], b[4:6], b[6:8], b[8:10], b[10:])
}

// T is one running test.
type T struct{ failures []string }

type stopTest struct{}

// Errorf fails the test and goes on.
func (t *T) Errorf(format string, args ...any) {
	t.failures = append(t.failures, fmt.Sprintf(format, args...))
}

// Fatalf fails the test and ends it.
func (t *T) Fatalf(format string, args ...any) {
	t.Errorf(format, args...)
	panic(stopTest{})
}

// Equal fails the test unless both are equal. 200 equals 200.0.
func (t *T) Equal(expected, actual any) {
	if !same(expected, actual) {
		t.Errorf("expected %s, got %s", show(expected), show(actual))
	}
}

// NotEqual fails the test when both are equal.
func (t *T) NotEqual(unexpected, actual any) {
	if same(unexpected, actual) {
		t.Errorf("didn't expect %s", show(actual))
	}
}

// True fails the test, with the message, when ok is false.
func (t *T) True(ok bool, message string) {
	if !ok {
		t.Errorf("%s", message)
	}
}

// Contains fails the test when text doesn't contain part.
func (t *T) Contains(text, part string) {
	if !strings.Contains(text, part) {
		t.Errorf("expected the text to contain %q", part)
	}
}

// NoError fails and ends the test when err isn't nil.
func (t *T) NoError(err error) {
	if err != nil {
		t.Fatalf("%v", err)
	}
}

// Test runs one named check; Funnel lists it under Tests.
func Test(name string, check func(t *T)) {
	t := &T{}
	func() {
		defer func() {
			if r := recover(); r != nil {
				if _, stopped := r.(stopTest); !stopped {
					t.Errorf("%s", describe(r))
				}
			}
		}()
		check(t)
	}()
	done := testResult{Name: name}
	if len(t.failures) > 0 {
		text := strings.Join(t.failures, "; ")
		done.Error = &text
	}
	result.Tests = append(result.Tests, done)
}

func number(v any) (float64, bool) {
	if n, ok := v.(json.Number); ok {
		f, err := n.Float64()
		return f, err == nil
	}
	x := reflect.ValueOf(v)
	switch {
	case !x.IsValid():
		return 0, false
	case x.CanInt():
		return float64(x.Int()), true
	case x.CanUint():
		return float64(x.Uint()), true
	case x.CanFloat():
		return x.Float(), true
	}
	return 0, false
}

func same(a, b any) bool {
	if reflect.DeepEqual(a, b) {
		return true
	}
	if a != nil && b != nil && reflect.TypeOf(a) == reflect.TypeOf(b) {
		return false
	}
	x, ok := number(a)
	y, too := number(b)
	return ok && too && x == y
}

func show(v any) string {
	if s, ok := v.(string); ok {
		return strconv.Quote(s)
	}
	return toText(v)
}

func toText(v any) string {
	switch x := v.(type) {
	case nil:
		return ""
	case string:
		return x
	case []byte:
		return string(x)
	case error:
		return x.Error()
	case fmt.Stringer:
		return x.String()
	case float64:
		return strconv.FormatFloat(x, 'f', -1, 64)
	}
	if b, err := json.Marshal(v); err == nil {
		return string(b)
	}
	return fmt.Sprint(v)
}

// describe names a panic and the script's line it came from.
func describe(r any) string {
	pcs := make([]uintptr, 64)
	frames := runtime.CallersFrames(pcs[:runtime.Callers(2, pcs)])
	for {
		f, more := frames.Next()
		if strings.HasSuffix(f.File, source) {
			return fmt.Sprintf("line %d: %v", f.Line, r)
		}
		if !more {
			return fmt.Sprint(r)
		}
	}
}

// Main is called by the program Funnel builds around a script.
func Main(file string, script func()) {
	source = file
	// What the script prints goes to the console; the result to stdout.
	out := os.Stdout
	os.Stdout = os.Stderr
	var in input
	if err := json.NewDecoder(os.Stdin).Decode(&in); err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
	if in.Variables != nil {
		values = in.Variables
	}
	*Request = RequestInfo{
		Name: in.Name, Method: in.Request.Method, URL: in.Request.URL,
		Headers: HeaderList{in.Request.Headers}, Body: in.Request.Body,
	}
	if r := in.Response; r != nil {
		*Response = ResponseInfo{
			Code: r.Code, Status: r.Status, Headers: HeaderList{r.Headers}, Body: r.Body,
			Time: time.Duration(r.TimeMs * float64(time.Millisecond)),
		}
	}
	func() {
		defer func() {
			if r := recover(); r != nil {
				result.Error = describe(r)
			}
		}()
		script()
	}()
	if Request.Headers.list == nil {
		Request.Headers.list = []header{}
	}
	result.Request = wireRequest{Request.Method, Request.URL, Request.Headers.list, Request.Body}
	if err := json.NewEncoder(out).Encode(result); err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
}
