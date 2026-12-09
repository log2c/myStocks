package main

import (
	"fmt"
	"os"
	"path/filepath"
	"regexp"
	"strings"
)

var hostEntry = regexp.MustCompile(`\{Name: "([^"]*)", IP: "([^"]*)", Port: (\d+)\}`)

func runHosts(outPath string) error {
	root, err := moduleRoot()
	if err != nil {
		return err
	}
	source, err := os.ReadFile(filepath.Join(root, "hosts.go"))
	if err != nil {
		return err
	}
	text := string(source)
	lists := []struct {
		goName   string
		rustName string
	}{
		{"mainHostList", "MAIN_HOSTS"},
		{"brokerHostList", "BROKER_HOSTS"},
		{"exHostList", "EX_HOSTS"},
		{"macHostList", "MAC_HOSTS"},
		{"macExHostList", "MAC_EX_HOSTS"},
		{"icfqsHostList", "ICFQS_HOSTS"},
	}
	var out strings.Builder
	out.WriteString("// Generated from hosts.go by `go run ./cmd/rustport hosts`. DO NOT EDIT.\n")
	out.WriteString("// Source: github.com/bensema/gotdx hosts.go\n\n")
	total := 0
	for _, list := range lists {
		marker := "var " + list.goName + " = []HostInfo{"
		start := strings.Index(text, marker)
		if start < 0 {
			return fmt.Errorf("host list %s not found", list.goName)
		}
		end := strings.Index(text[start:], "\n}")
		if end < 0 {
			return fmt.Errorf("host list %s end not found", list.goName)
		}
		body := text[start : start+end]
		matches := hostEntry.FindAllStringSubmatch(body, -1)
		total += len(matches)
		fmt.Fprintf(&out, "pub static %s: &[(&str, &str, u16)] = &[\n", list.rustName)
		for _, match := range matches {
			fmt.Fprintf(&out, "    (%q, %q, %s),\n", match[1], match[2], match[3])
		}
		out.WriteString("];\n\n")
	}
	if total != 107 {
		return fmt.Errorf("expected 107 hosts, got %d", total)
	}
	if err := os.MkdirAll(filepath.Dir(outPath), 0o755); err != nil {
		return err
	}
	if err := os.WriteFile(outPath, []byte(out.String()), 0o644); err != nil {
		return err
	}
	fmt.Printf("wrote %s (%d hosts)\n", outPath, total)
	return nil
}
