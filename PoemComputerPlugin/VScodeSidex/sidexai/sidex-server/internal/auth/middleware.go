// Package auth carries the request-scoped user identity that internal/api
// handlers read via GetUser and UserIDFromContext.
//
// This server used to run as multi-tenant SaaS behind WorkOS, verifying
// SideX- and WorkOS-issued JWTs on every request. It now ships only as the
// local agent process the desktop app launches on loopback for a single
// user, with SIDEX_NO_AUTH=1 — there is no remote auth provider left to
// verify a token against. What remains is the UserContext plumbing,
// populated unconditionally by DevUserMiddleware.
package auth

import (
	"context"
	"crypto/subtle"
	"log"
	"net"
	"net/http"
	"os"
	"strings"
)

// UserContext is the user attached to a request's context. In this
// single-user deployment it always describes the local user, but the shape
// is kept because handlers across internal/api read it through GetUser.
type UserContext struct {
	UserID    string
	Email     string
	Plan      string
	ExpiresAt int64
}

type contextKey string

const UserContextKey contextKey = "user"

// UnauthenticatedEnv is the opt-in switch for DevUserMiddleware. Off unless it is set to 1 or true.
const UnauthenticatedEnv = "SIDEX_ALLOW_UNAUTHENTICATED"

// UnauthenticatedEnabled reports whether SIDEX_ALLOW_UNAUTHENTICATED is explicitly 1 or true.
func UnauthenticatedEnabled() bool {
	switch strings.ToLower(strings.TrimSpace(os.Getenv(UnauthenticatedEnv))) {
	case "1", "true":
		return true
	}
	return false
}

// DevUserMiddleware injects the local user into every request's context, but only when
// SIDEX_ALLOW_UNAUTHENTICATED is explicitly set to 1 or true. Otherwise it fails closed: every
// request (except CORS preflight) is refused with 401, so a server started without a per-launch
// token never silently serves the agent to whoever can reach the port.
func DevUserMiddleware() func(http.Handler) http.Handler {
	if !UnauthenticatedEnabled() {
		return func(next http.Handler) http.Handler {
			return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
				if r.Method == http.MethodOptions {
					next.ServeHTTP(w, r)
					return
				}
				http.Error(w, `{"error":"unauthorized: no auth token configured (set SIDEX_AUTH_TOKEN)"}`, http.StatusUnauthorized)
			})
		}
	}
	log.Printf("WARNING: %s is set. Requests are NOT authenticated: every caller is treated as the local user. This server executes shell commands; do not expose it beyond loopback without your own authentication in front of it.", UnauthenticatedEnv)
	localEmail := os.Getenv("SIDEX_DEV_USER")
	return func(next http.Handler) http.Handler {
		return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
			ctx := context.WithValue(r.Context(), UserContextKey, &UserContext{
				UserID: "local",
				Email:  localEmail,
				Plan:   "local",
			})
			next.ServeHTTP(w, r.WithContext(ctx))
		})
	}
}

// LoopbackHostGuard rejects requests whose Host header does not name a loopback address. A web
// page on another site can point its own DNS name at 127.0.0.1 (DNS rebinding), but the browser
// still sends that name in Host, so refusing any other Host closes that path. Apply it only when
// the server binds to loopback; a deliberate non-loopback deployment sits behind its own proxy.
func LoopbackHostGuard(next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if !IsLoopbackHost(r.Host) {
			http.Error(w, `{"error":"host not allowed"}`, http.StatusForbidden)
			return
		}
		next.ServeHTTP(w, r)
	})
}

// IsLoopbackHost reports whether a Host header value (with or without a port) names a loopback
// address: 127.0.0.1, localhost or ::1.
func IsLoopbackHost(hostport string) bool {
	name := hostport
	if h, _, err := net.SplitHostPort(hostport); err == nil {
		name = h
	}
	switch strings.ToLower(name) {
	case "127.0.0.1", "localhost", "::1", "[::1]":
		return true
	}
	return false
}

// GetUser retrieves the authenticated user from the request context.
func GetUser(ctx context.Context) *UserContext {
	user, _ := ctx.Value(UserContextKey).(*UserContext)
	return user
}

// UserIDFromContext returns the request's user id, or "" when unauthenticated.
func UserIDFromContext(ctx context.Context) string {
	if u := GetUser(ctx); u != nil {
		return u.UserID
	}
	return ""
}

// The three functions below back the old hosted-SaaS login/token-exchange
// endpoints in internal/api/postgres_handlers.go (GetAuthSession,
// ExchangeToken), which are still wired up in cmd/server/main.go. They are
// stubbed to fail rather than deleted, since removing an exported name
// another package depends on is outside this file's scope. In practice they
// are already unreachable in the desktop build: both callers early-return
// once usage.GetPostgres() is nil, which it always is without
// SIDEX_DATABASE_URL. Removing those routes and this stub trio is a
// follow-up that touches internal/api and main.go's route table.

// TokenEnv carries the per-launch secret the desktop supervisor generates and hands to this
// process. When set, protected routes require it.
const TokenEnv = "SIDEX_AUTH_TOKEN"

// minTokenLen refuses trivially guessable secrets; the supervisor generates 64 hex characters.
const minTokenLen = 32

// isWebSocketUpgrade reports whether the request is a WebSocket handshake.
func isWebSocketUpgrade(r *http.Request) bool {
	return strings.EqualFold(r.Header.Get("Upgrade"), "websocket")
}

// requestToken extracts the presented secret: `Authorization: Bearer <t>` for fetch, or the
// `token` query parameter for WebSocket handshakes only (browsers cannot set headers on those).
// Plain HTTP requests may not carry the secret in the URL, where it would leak into logs.
func requestToken(r *http.Request) string {
	if h := r.Header.Get("Authorization"); len(h) > 7 && strings.EqualFold(h[:7], "Bearer ") {
		return strings.TrimSpace(h[7:])
	}
	if isWebSocketUpgrade(r) {
		return r.URL.Query().Get("token")
	}
	return ""
}

// TokenMiddleware requires the per-launch secret on every request it wraps and, when it matches,
// treats the caller as the local user. It returns ok=false when no usable secret is configured,
// so the caller can fall back to the older opt-in behaviour. Comparison is constant time.
func TokenMiddleware() (mw func(http.Handler) http.Handler, ok bool) {
	secret := strings.TrimSpace(os.Getenv(TokenEnv))
	if len(secret) < minTokenLen {
		return nil, false
	}
	want := []byte(secret)
	localEmail := os.Getenv("SIDEX_DEV_USER")
	return func(next http.Handler) http.Handler {
		return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
			if r.Method == http.MethodOptions {
				next.ServeHTTP(w, r)
				return
			}
			got := []byte(requestToken(r))
			if subtle.ConstantTimeCompare(got, want) != 1 {
				http.Error(w, `{"error":"unauthorized"}`, http.StatusUnauthorized)
				return
			}
			ctx := context.WithValue(r.Context(), UserContextKey, &UserContext{
				UserID: "local",
				Email:  localEmail,
				Plan:   "local",
			})
			next.ServeHTTP(w, r.WithContext(ctx))
		})
	}, true
}
