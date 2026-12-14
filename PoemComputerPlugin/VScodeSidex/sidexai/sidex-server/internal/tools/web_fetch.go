package tools

import (
	"context"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/url"
	"time"

	"github.com/sidex-ai/sidex-server/internal/compress"
)

func init_web_fetch(r *Registry) {
	r.tools["web_fetch"] = Tool{
		Name: "web_fetch",
		Description: `Fetch a URL and return its HTTP response body as text. Use this to read documentation pages, API responses, or web content the user referenced. Has a 500KB body cap and 15-second timeout.

Only fetch URLs the user provided or that you found in their local files — do NOT guess or construct URLs speculatively. Returns the HTTP status code followed by the body content.`,
		Parameters: map[string]interface{}{
			"type": "object",
			"properties": map[string]interface{}{
				"url": map[string]interface{}{"type": "string", "description": "Fully-qualified http(s) URL."},
			},
			"required": []string{"url"},
		},
	}
}

func (r *Registry) webFetch(args map[string]interface{}) ExecutionResult {
	rawURL := str(args, "url")
	if rawURL == "" {
		return ExecutionResult{Error: "url is required"}
	}
	if err := validateFetchURL(rawURL); err != nil {
		return ExecutionResult{Error: err.Error()}
	}

	// Validate the address actually dialed (not a separate earlier lookup) so DNS rebinding
	// cannot swap in a private IP, and never route through an environment proxy.
	dialer := &net.Dialer{Timeout: 10 * time.Second}
	transport := &http.Transport{
		Proxy: nil,
		DialContext: func(ctx context.Context, network, addr string) (net.Conn, error) {
			host, port, err := net.SplitHostPort(addr)
			if err != nil {
				return nil, err
			}
			ips, err := net.DefaultResolver.LookupIPAddr(ctx, host)
			if err != nil {
				return nil, err
			}
			for _, ia := range ips {
				if isPrivateFetchIP(ia.IP) {
					return nil, fmt.Errorf("refusing to fetch private, local, or link-local address %s", ia.IP)
				}
			}
			for _, ia := range ips {
				if c, derr := dialer.DialContext(ctx, network, net.JoinHostPort(ia.IP.String(), port)); derr == nil {
					return c, nil
				}
			}
			return nil, fmt.Errorf("could not connect to %s", host)
		},
		TLSHandshakeTimeout: 10 * time.Second,
	}
	client := &http.Client{
		Transport: transport,
		Timeout:   15 * time.Second,
		CheckRedirect: func(req *http.Request, via []*http.Request) error {
			if len(via) >= 5 {
				return fmt.Errorf("stopped after 5 redirects")
			}
			return validateFetchURL(req.URL.String())
		},
	}
	req, err := http.NewRequest("GET", rawURL, nil)
	if err != nil {
		return ExecutionResult{Error: err.Error()}
	}
	req.Header.Set("User-Agent", "Sidex/1.0")

	resp, err := client.Do(req)
	if err != nil {
		return ExecutionResult{Error: err.Error()}
	}
	defer resp.Body.Close()

	body, err := io.ReadAll(io.LimitReader(resp.Body, 500000))
	if err != nil {
		return ExecutionResult{Error: err.Error()}
	}

	result := fmt.Sprintf("HTTP %d\n\n%s", resp.StatusCode, string(body))
	if len(result) > 100000 {
		result = compress.SummarizeToolOutput(result, 100000)
	}
	return ExecutionResult{Output: result}
}

func validateFetchURL(rawURL string) error {
	u, err := url.Parse(rawURL)
	if err != nil {
		return err
	}
	if u.Scheme != "http" && u.Scheme != "https" {
		return fmt.Errorf("web_fetch only supports http and https URLs")
	}
	host := u.Hostname()
	if host == "" {
		return fmt.Errorf("url must include a host")
	}
	ips, err := net.LookupIP(host)
	if err != nil {
		return fmt.Errorf("failed to resolve host: %w", err)
	}
	for _, ip := range ips {
		if isPrivateFetchIP(ip) {
			return fmt.Errorf("refusing to fetch private, local, or link-local address %s", ip.String())
		}
	}
	return nil
}

var cgnatNet = func() *net.IPNet { _, n, _ := net.ParseCIDR("100.64.0.0/10"); return n }()

func isPrivateFetchIP(ip net.IP) bool {
	if ip4 := ip.To4(); ip4 != nil && cgnatNet.Contains(ip4) {
		return true // carrier-grade NAT, includes some cloud metadata endpoints
	}
	return ip.IsLoopback() ||
		ip.IsPrivate() ||
		ip.IsUnspecified() ||
		ip.IsLinkLocalUnicast() ||
		ip.IsLinkLocalMulticast() ||
		ip.IsMulticast()
}
