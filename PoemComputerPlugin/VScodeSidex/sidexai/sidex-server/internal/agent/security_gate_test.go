package agent

import "testing"

func gate(cmd string) bool {
	return !SecurityGateHook(&HookContext{Command: cmd}).Allow
}

func TestSecurityGateBlocks(t *testing.T) {
	for _, c := range []string{
		"rm -rf /",
		"rm  -rf   /",
		"sudo rm -rf /*",
		"rm -rf ~",
		"cd x && rm -rf /",
		`sh -c "rm -rf /"`,
		"mkfs.ext4 /dev/sda1",
		"dd if=/dev/zero of=/dev/sda",
		":(){ :|:& };:",
		"shutdown -h now",
		"sudo shutdown now",
		"halt",
		"ls; init 0",
		`psql -c "DROP TABLE users"`,
		"mysql -e 'delete from users'",
		"kill -9 1",
		"format c:",
	} {
		if !gate(c) {
			t.Errorf("should block: %q", c)
		}
	}
}

func TestSecurityGateAllowsOrdinaryCommands(t *testing.T) {
	for _, c := range []string{
		"rm -rf /tmp/build",
		"rm -rf ./node_modules",
		"rm -rf ~/project/dist",
		`git commit -m "fix shutdown race"`,
		`grep "delete from" -r src`,
		"cat docs/halt.md",
		"ls asphalt/roads",
		"echo shutdown",
		"git log --grep=halt",
		"go test ./...",
		"kill -9 12345",
		"npm run shutdown-hooks",
	} {
		if gate(c) {
			t.Errorf("should allow: %q", c)
		}
	}
}
