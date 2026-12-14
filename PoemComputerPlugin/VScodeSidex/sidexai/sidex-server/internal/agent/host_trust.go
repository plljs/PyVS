package agent

import (
	"encoding/json"
	"net/url"
	"regexp"
	"strings"
	"sync"

	"github.com/sidex-ai/sidex-server/internal/ai"
)

// HostTrust records the hosts the user has approved for web_fetch during one connection.
//
// web_fetch is an exfiltration channel: injected instructions can make the model put workspace
// data into a URL it fetches. Approval is therefore per destination host, not per tool, so the
// user is asked once for each new site and never for a site they already named themselves.
type HostTrust struct {
	mu    sync.Mutex
	hosts map[string]bool
}

func NewHostTrust() *HostTrust { return &HostTrust{hosts: map[string]bool{}} }

func (t *HostTrust) Has(host string) bool {
	if t == nil {
		return false
	}
	t.mu.Lock()
	defer t.mu.Unlock()
	return t.hosts[host]
}

func (t *HostTrust) Add(host string) {
	if t == nil || host == "" {
		return
	}
	t.mu.Lock()
	t.hosts[host] = true
	t.mu.Unlock()
}

var urlInText = regexp.MustCompile("https?://[^\\s<>\"'`)\\]]+")

// FetchHost returns the lower-cased hostname web_fetch would contact, or "" if the arguments do
// not hold a usable http(s) URL.
func FetchHost(argsJSON string) string {
	var args struct {
		URL string `json:"url"`
	}
	if json.Unmarshal([]byte(argsJSON), &args) != nil {
		return ""
	}
	u, err := url.Parse(strings.TrimSpace(args.URL))
	if err != nil || (u.Scheme != "http" && u.Scheme != "https") {
		return ""
	}
	return strings.ToLower(u.Hostname())
}

// hostsNamedByUser collects hosts from URLs the user typed themselves. Only user-role messages
// count: tool output and file contents are attacker-controllable and must not self-approve.
func hostsNamedByUser(msgs []ai.Message) map[string]bool {
	out := map[string]bool{}
	for _, m := range msgs {
		if m.Role != ai.RoleUser {
			continue
		}
		for _, raw := range urlInText.FindAllString(m.Content, -1) {
			if u, err := url.Parse(raw); err == nil && u.Hostname() != "" {
				out[strings.ToLower(u.Hostname())] = true
			}
		}
	}
	return out
}

// WebFetchApprovalHost reports whether this tool call needs a per-host approval and, if so, for
// which host. Unparseable web_fetch calls return ("", false): the tool itself rejects them.
// Auto-approve mode (yolo) is left to the normal permission flow.
func WebFetchApprovalHost(cfg *Config, msgs []ai.Message, tc ai.ToolCall) (string, bool) {
	if tc.Function.Name != "web_fetch" {
		return "", false
	}
	if cfg != nil && cfg.PermMode == PermissionAutoAll {
		return "", false
	}
	host := FetchHost(tc.Function.Arguments)
	if host == "" {
		return "", false
	}
	if cfg != nil && cfg.TrustedHosts.Has(host) {
		return "", false
	}
	if hostsNamedByUser(msgs)[host] {
		return "", false
	}
	return host, true
}
