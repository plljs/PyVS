package auth

import (
	"context"
	"net/http"
	"net/http/httptest"
	"testing"
)

// Unauthenticated access is opt-in: DevUserMiddleware injects the local user only when
// SIDEX_ALLOW_UNAUTHENTICATED is explicitly 1 or true. The desktop app sets it deliberately.

func serveWithMiddleware(t *testing.T) *UserContext {
	t.Helper()
	var got *UserContext
	handler := DevUserMiddleware()(http.HandlerFunc(func(_ http.ResponseWriter, r *http.Request) {
		got = GetUser(r.Context())
	}))
	handler.ServeHTTP(httptest.NewRecorder(), httptest.NewRequest(http.MethodGet, "/v1/health", nil))
	return got
}

func TestDevUserMiddlewareIsOffByDefault(t *testing.T) {
	t.Setenv(UnauthenticatedEnv, "")
	if got := serveWithMiddleware(t); got != nil {
		t.Fatalf("user injected without opt-in: %+v", got)
	}
}

// Without the opt-in the middleware must fail closed, not pass requests through.
func TestDevUserMiddlewareFailsClosedByDefault(t *testing.T) {
	t.Setenv(UnauthenticatedEnv, "")
	called := false
	h := DevUserMiddleware()(http.HandlerFunc(func(_ http.ResponseWriter, _ *http.Request) { called = true }))
	rec := httptest.NewRecorder()
	h.ServeHTTP(rec, httptest.NewRequest(http.MethodGet, "/v1/stream", nil))
	if rec.Code != http.StatusUnauthorized || called {
		t.Fatalf("status=%d called=%v, want 401 and handler not called", rec.Code, called)
	}
}

func TestDevUserMiddlewareOnlyAcceptsExplicitTrueValues(t *testing.T) {
	for _, value := range []string{"0", "false", "yes", "2", " "} {
		t.Setenv(UnauthenticatedEnv, value)
		if got := serveWithMiddleware(t); got != nil {
			t.Errorf("%q enabled the middleware", value)
		}
	}
	for _, value := range []string{"1", "true", "TRUE"} {
		t.Setenv(UnauthenticatedEnv, value)
		if got := serveWithMiddleware(t); got == nil {
			t.Errorf("%q did not enable the middleware", value)
		}
	}
}

func TestDevUserMiddlewareInjectsLocalUserWhenEnabled(t *testing.T) {
	t.Setenv(UnauthenticatedEnv, "1")
	var gotID string
	handler := DevUserMiddleware()(http.HandlerFunc(func(_ http.ResponseWriter, r *http.Request) {
		gotID = UserIDFromContext(r.Context())
	}))
	handler.ServeHTTP(httptest.NewRecorder(), httptest.NewRequest(http.MethodGet, "/v1/health", nil))
	if gotID != "local" {
		t.Errorf("UserIDFromContext = %q, want %q", gotID, "local")
	}
}

func TestDevUserMiddlewareUsesConfiguredEmail(t *testing.T) {
	t.Setenv(UnauthenticatedEnv, "1")
	t.Setenv("SIDEX_DEV_USER", "me@example.com")

	got := serveWithMiddleware(t)
	if got == nil || got.Email != "me@example.com" {
		t.Fatalf("email not carried through: %+v", got)
	}
}

func TestIsLoopbackHost(t *testing.T) {
	ok := []string{"127.0.0.1", "127.0.0.1:7433", "localhost", "localhost:7433", "[::1]:7433", "::1", "[::1]"}
	for _, h := range ok {
		if !IsLoopbackHost(h) {
			t.Errorf("IsLoopbackHost(%q) = false, want true", h)
		}
	}
	bad := []string{"", "evil.example.com", "evil.example.com:7433", "127.0.0.1.evil.com:7433", "192.168.1.5:7433", "0.0.0.0:7433"}
	for _, h := range bad {
		if IsLoopbackHost(h) {
			t.Errorf("IsLoopbackHost(%q) = true, want false", h)
		}
	}
}

func TestLoopbackHostGuardRejectsForeignHost(t *testing.T) {
	called := false
	handler := LoopbackHostGuard(http.HandlerFunc(func(_ http.ResponseWriter, _ *http.Request) {
		called = true
	}))

	req := httptest.NewRequest(http.MethodGet, "/v1/health", nil)
	req.Host = "attacker.example.com:7433"
	rec := httptest.NewRecorder()
	handler.ServeHTTP(rec, req)
	if rec.Code != http.StatusForbidden || called {
		t.Errorf("foreign Host: status=%d called=%v, want 403 and not called", rec.Code, called)
	}

	called = false
	req = httptest.NewRequest(http.MethodGet, "/v1/health", nil)
	req.Host = "127.0.0.1:7433"
	rec = httptest.NewRecorder()
	handler.ServeHTTP(rec, req)
	if !called {
		t.Errorf("loopback Host: handler not called, status=%d", rec.Code)
	}
}

// Some code paths run outside a request, so the accessors must cope with a
// bare context rather than panic.
func TestAccessorsDegradeOnBareContext(t *testing.T) {
	if u := GetUser(context.Background()); u != nil {
		t.Errorf("GetUser on a bare context = %+v, want nil", u)
	}
	if id := UserIDFromContext(context.Background()); id != "" {
		t.Errorf("UserIDFromContext on a bare context = %q, want empty", id)
	}
}

func tokenHandler(t *testing.T) http.Handler {
	t.Helper()
	mw, ok := TokenMiddleware()
	if !ok {
		t.Fatal("TokenMiddleware not enabled")
	}
	return mw(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if UserIDFromContext(r.Context()) != "local" {
			http.Error(w, "no user", http.StatusInternalServerError)
			return
		}
		w.WriteHeader(http.StatusNoContent)
	}))
}

func TestTokenMiddlewareDisabledWithoutUsableSecret(t *testing.T) {
	t.Setenv(TokenEnv, "short")
	if _, ok := TokenMiddleware(); ok {
		t.Fatal("a short secret must not enable the middleware")
	}
	t.Setenv(TokenEnv, "")
	if _, ok := TokenMiddleware(); ok {
		t.Fatal("an empty secret must not enable the middleware")
	}
}

func TestTokenMiddlewareRequiresMatchingToken(t *testing.T) {
	secret := "0123456789abcdef0123456789abcdef0123456789abcdef"
	t.Setenv(TokenEnv, secret)
	h := tokenHandler(t)

	cases := []struct {
		name   string
		header string
		query  string
		want   int
	}{
		{"missing", "", "", http.StatusUnauthorized},
		{"wrong bearer", "Bearer nope", "", http.StatusUnauthorized},
		{"wrong query", "", "?token=nope", http.StatusUnauthorized},
		{"bearer ok", "Bearer " + secret, "", http.StatusNoContent},
		{"query ok on websocket", "", "?token=" + secret, http.StatusNoContent},
		{"query rejected on plain http", "", "?token=" + secret, http.StatusUnauthorized},
	}
	for _, c := range cases {
		req := httptest.NewRequest(http.MethodGet, "/v1/stream"+c.query, nil)
		if c.name == "query ok on websocket" {
			req.Header.Set("Upgrade", "websocket")
		}
		if c.header != "" {
			req.Header.Set("Authorization", c.header)
		}
		rec := httptest.NewRecorder()
		h.ServeHTTP(rec, req)
		if rec.Code != c.want {
			t.Errorf("%s: status=%d want %d", c.name, rec.Code, c.want)
		}
	}
}
