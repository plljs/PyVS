package agent

import (
	"fmt"
	"strings"
	"sync"
)

// SecurityGateHook is a best-effort guard against the model running an obviously destructive
// command by mistake (for example "rm -rf /").
//
// It is NOT a security boundary and does not defend against a malicious prompt or repository:
// a command can always be rewritten (variables, $(...), base64, scripts) to avoid a pattern list.
// The real protections are the permission prompts, workspace trust for hooks.json, and the
// sandbox. Treat a match here as "stop and think", not as proof that everything else is safe.
//
// To avoid blocking ordinary commands, text is lower-cased with whitespace collapsed and matched
// at word boundaries; "shutdown"/"halt" only count as the command being run (not as an argument
// such as git commit -m "fix shutdown race"), and SQL statements only count when handed to a SQL
// client.
func SecurityGateHook(ctx *HookContext) *HookResult {
	cmd := ctx.Command
	if cmd == "" {
		if raw, ok := ctx.ToolArgs["command"].(string); ok {
			cmd = raw
		}
	}
	if cmd == "" {
		return DefaultHookResult()
	}
	if pattern, bad := matchDangerous(cmd); bad {
		return &HookResult{
			Allow:  false,
			Inject: "Hook [SecurityGate] blocked this command: matches dangerous pattern \"" + pattern + "\". Refusing to execute.",
		}
	}
	return DefaultHookResult()
}

// normalize lower-cases s and collapses every run of whitespace to a single space.
func normalize(s string) string {
	return strings.Join(strings.Fields(strings.ToLower(s)), " ")
}

// splitCommands splits on ; && || | and newlines (outside quotes) and normalises each piece.
func splitCommands(cmd string) []string {
	var cur strings.Builder
	var out []string
	var quote rune
	flush := func() {
		if t := normalize(cur.String()); t != "" {
			out = append(out, t)
		}
		cur.Reset()
	}
	for _, c := range cmd {
		switch {
		case quote != 0:
			if c == quote {
				quote = 0
			}
			cur.WriteRune(c)
		case c == '\'' || c == '"':
			quote = c
			cur.WriteRune(c)
		case c == ';' || c == '|' || c == '&' || c == '\n':
			flush()
		default:
			cur.WriteRune(c)
		}
	}
	flush()
	return out
}

// anywhere patterns are destructive wherever they appear in a command (including inside
// "sh -c ..."). A pattern ending in "/" or "~" must be followed by end, space or "*" so that
// "rm -rf /tmp/build" is not mistaken for "rm -rf /".
var anywherePatterns = []string{
	"rm -rf /",
	"rm -rf /*",
	"rm -rf ~",
	"mkfs.",
	"dd if=/dev/zero",
	"dd if=/dev/random",
	"> /dev/sda",
	"chmod -r 777 /",
	"format c:",
	"del /f /s /q c:",
	"kill -9 1",
}

// commandWordPatterns only count when they are the command being run.
var commandWordPatterns = []string{"shutdown", "halt", "init 0"}

// sqlPatterns only count when the command is a SQL client.
var sqlPatterns = []string{"drop table", "drop database", "truncate table", "delete from"}

var sqlClients = map[string]bool{"psql": true, "mysql": true, "mariadb": true, "sqlite3": true, "sqlcmd": true, "mongosh": true}

const forkBomb = ":(){:|:&};:"

func matchDangerous(cmd string) (string, bool) {
	if strings.Contains(strings.Join(strings.Fields(cmd), ""), forkBomb) {
		return forkBomb, true
	}
	for _, seg := range splitCommands(cmd) {
		for _, p := range anywherePatterns {
			if containsAtBoundary(seg, p) {
				return p, true
			}
		}
		words := strings.Fields(seg)
		for len(words) > 0 && (words[0] == "sudo" || words[0] == "doas" || words[0] == "env" || strings.Contains(words[0], "=")) {
			words = words[1:]
		}
		if len(words) == 0 {
			continue
		}
		head := strings.Join(words, " ")
		for _, p := range commandWordPatterns {
			if head == p || strings.HasPrefix(head, p+" ") {
				return p, true
			}
		}
		exe := words[0]
		if i := strings.LastIndexAny(exe, "/\\"); i >= 0 {
			exe = exe[i+1:]
		}
		if sqlClients[exe] {
			for _, p := range sqlPatterns {
				if containsAtBoundary(seg, p) {
					return p, true
				}
			}
		}
	}
	return "", false
}

func isWordByte(b byte) bool {
	return b >= 'a' && b <= 'z' || b >= '0' && b <= '9' || b == '_' || b == '-' || b == '.'
}

// containsAtBoundary reports whether pattern occurs in seg without being part of a longer word.
func containsAtBoundary(seg, pattern string) bool {
	pattern = normalize(pattern)
	for from := 0; from+len(pattern) <= len(seg); {
		i := strings.Index(seg[from:], pattern)
		if i < 0 {
			return false
		}
		i += from
		end := i + len(pattern)
		last := pattern[len(pattern)-1]
		beforeOK := i == 0 || !isWordByte(seg[i-1]) || !isWordByte(pattern[0])
		var afterOK bool
		switch {
		case end == len(seg):
			afterOK = true
		case last == '.':
			// prefix pattern such as "mkfs." that is meant to be followed by a suffix
			afterOK = true
		case last == '/' || last == '~':
			// root or home itself, not a path below it
			afterOK = seg[end] == ' ' || seg[end] == '*' || seg[end] == '"' || seg[end] == '\''
		default:
			afterOK = !isWordByte(seg[end]) || !isWordByte(last)
		}
		if beforeOK && afterOK {
			return true
		}
		from = i + 1
	}
	return false
}

// MakeAutoFormatHook returns a hook that injects a formatting reminder
// after file edits. If formatter is empty, it defaults to detecting
// the project's configured formatter.
func MakeAutoFormatHook(formatter string) HookHandler {
	return func(ctx *HookContext) *HookResult {
		if ctx.FilePath == "" {
			return DefaultHookResult()
		}
		if formatter == "" {
			formatter = detectFormatter(ctx.FilePath)
		}
		if formatter == "" {
			return DefaultHookResult()
		}
		return &HookResult{
			Allow:  true,
			Inject: "Note: file " + ctx.FilePath + " was edited. Consider running formatter: " + formatter,
		}
	}
}

func detectFormatter(path string) string {
	lower := strings.ToLower(path)
	switch {
	case strings.HasSuffix(lower, ".go"):
		return "gofmt"
	case strings.HasSuffix(lower, ".rs"):
		return "rustfmt"
	case strings.HasSuffix(lower, ".py"):
		return "black"
	case strings.HasSuffix(lower, ".ts"), strings.HasSuffix(lower, ".tsx"),
		strings.HasSuffix(lower, ".js"), strings.HasSuffix(lower, ".jsx"):
		return "prettier"
	default:
		return ""
	}
}

// MakeCostAlertHook returns a hook that fires a warning when the session
// cost exceeds the given threshold (in dollars).
func MakeCostAlertHook(threshold float64) HookHandler {
	var once sync.Once
	var alerted bool
	var mu sync.Mutex

	return func(ctx *HookContext) *HookResult {
		costVal, ok := ctx.Metadata["session_cost"]
		if !ok {
			return DefaultHookResult()
		}
		cost, ok := costVal.(float64)
		if !ok {
			return DefaultHookResult()
		}

		mu.Lock()
		wasAlerted := alerted
		mu.Unlock()

		if wasAlerted {
			return DefaultHookResult()
		}

		if cost >= threshold {
			once.Do(func() {
				mu.Lock()
				alerted = true
				mu.Unlock()
			})
			return &HookResult{
				Allow:  true,
				Inject: formatCostAlert(cost, threshold),
			}
		}
		return DefaultHookResult()
	}
}

func formatCostAlert(cost, threshold float64) string {
	return fmt.Sprintf(
		"[CostAlert] Session cost ($%.2f) has exceeded the configured threshold ($%.2f). Consider wrapping up or starting a new session.",
		cost, threshold,
	)
}

// LoopBreakerHook detects repetitive tool call patterns that indicate
// the agent is stuck in a loop. It enhances the existing DetectLoop
// mechanism by looking at broader patterns beyond identical consecutive calls.
func LoopBreakerHook(ctx *HookContext) *HookResult {
	if len(ctx.Messages) < 6 {
		return DefaultHookResult()
	}

	recent := make([]loopCallSig, 0, 12)
	for i := len(ctx.Messages) - 1; i >= 0 && len(recent) < 12; i-- {
		m := ctx.Messages[i]
		if m.Role != "assistant" || len(m.ToolCalls) == 0 {
			continue
		}
		for _, tc := range m.ToolCalls {
			recent = append(recent, loopCallSig{
				name: tc.Function.Name,
				args: NormalizeArgs(tc.Function.Arguments),
			})
		}
	}

	if pattern := detectAlternatingPattern(recent); pattern != "" {
		return &HookResult{
			Allow:  true,
			Inject: "[LoopBreaker] Detected repetitive pattern: " + pattern + ". You appear to be stuck in a loop. Stop and try a completely different approach.",
		}
	}

	return DefaultHookResult()
}

type loopCallSig struct {
	name string
	args string
}

func detectAlternatingPattern(calls []loopCallSig) string {
	if len(calls) < 6 {
		return ""
	}

	// Check for A-B-A-B-A-B pattern (period=2)
	if len(calls) >= 6 {
		a, b := calls[0], calls[1]
		matches := 0
		for i := 2; i+1 < len(calls); i += 2 {
			if calls[i] == a && calls[i+1] == b {
				matches++
			}
		}
		if matches >= 2 {
			return a.name + " <-> " + b.name + " (alternating)"
		}
	}

	// Check for same tool with different args repeated many times
	if len(calls) >= 5 {
		name := calls[0].name
		sameToolCount := 0
		for _, c := range calls[:5] {
			if c.name == name {
				sameToolCount++
			}
		}
		if sameToolCount >= 4 {
			return fmt.Sprintf("%s called %d of last 5 turns", name, sameToolCount)
		}
	}

	return ""
}

// ExplorationNudgeHook is a safety net that fires only when the agent has
// used an unusually large number of turns (20+) without making any edits.
// This catches pathological exploration loops, not normal behavior.
func ExplorationNudgeHook(ctx *HookContext) *HookResult {
	if ctx.Event != HookBeforeTurn {
		return DefaultHookResult()
	}
	if ctx.TurnNumber < 20 {
		return DefaultHookResult()
	}

	editTools := map[string]bool{
		"edit_file": true, "write_file": true, "create_file": true,
	}

	totalToolTurns := 0
	hasEdit := false
	for _, m := range ctx.Messages {
		if m.Role != "assistant" || len(m.ToolCalls) == 0 {
			continue
		}
		totalToolTurns++
		for _, tc := range m.ToolCalls {
			if editTools[tc.Function.Name] {
				hasEdit = true
			}
		}
	}

	if !hasEdit && totalToolTurns >= 20 {
		return &HookResult{
			Allow:  true,
			Inject: fmt.Sprintf("[SYSTEM] %d tool calls with no edits. Commit to a fix now — state which file to edit and make the change.", totalToolTurns),
		}
	}

	return DefaultHookResult()
}

// VerifyAfterEditHook reminds the agent to run tests after making edits,
// only if it's been 3+ turns since the last edit with no test execution.
func VerifyAfterEditHook(ctx *HookContext) *HookResult {
	if ctx.Event != HookBeforeTurn {
		return DefaultHookResult()
	}

	editTools := map[string]bool{
		"edit_file": true, "write_file": true, "create_file": true,
	}

	hasEdit := false
	lastEditTurn := -1
	ranTestAfterEdit := false
	turnIdx := 0

	for _, m := range ctx.Messages {
		if m.Role != "assistant" || len(m.ToolCalls) == 0 {
			continue
		}
		for _, tc := range m.ToolCalls {
			if editTools[tc.Function.Name] {
				hasEdit = true
				lastEditTurn = turnIdx
				ranTestAfterEdit = false
			}
			if tc.Function.Name == "shell" && lastEditTurn >= 0 && turnIdx > lastEditTurn {
				args := tc.Function.Arguments
				if strings.Contains(args, "test") || strings.Contains(args, "pytest") || strings.Contains(args, "runtests") {
					ranTestAfterEdit = true
				}
			}
		}
		turnIdx++
	}

	if hasEdit && !ranTestAfterEdit && turnIdx-lastEditTurn >= 3 {
		return &HookResult{
			Allow:  true,
			Inject: "[SYSTEM] You edited files but haven't verified. Run the tests now.",
		}
	}

	return DefaultHookResult()
}
