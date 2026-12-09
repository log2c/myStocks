// Command rustport generates the Go-side parity artifacts consumed by the
// Rust port: the exported-API inventory and protocol fixtures.
package main

import (
	"flag"
	"fmt"
	"os"
)

func main() {
	if len(os.Args) < 2 {
		usage()
		os.Exit(2)
	}
	switch os.Args[1] {
	case "inventory":
		fs := flag.NewFlagSet("inventory", flag.ExitOnError)
		out := fs.String("out", "../../parity/inventory.json", "output JSON path")
		_ = fs.Parse(os.Args[2:])
		if err := runInventory(*out); err != nil {
			fmt.Fprintln(os.Stderr, "inventory:", err)
			os.Exit(1)
		}
	case "fixtures":
		fs := flag.NewFlagSet("fixtures", flag.ExitOnError)
		out := fs.String("out", "../../fixtures/proto", "output directory")
		online := fs.Bool("online", true, "capture fixtures from live TDX servers")
		only := fs.String("only", "", "capture only the named protocol")
		_ = fs.Parse(os.Args[2:])
		if err := runFixtures(*out, *online, *only); err != nil {
			fmt.Fprintln(os.Stderr, "fixtures:", err)
			os.Exit(1)
		}
	case "hosts":
		fs := flag.NewFlagSet("hosts", flag.ExitOnError)
		out := fs.String("out", "../../crates/gotdx-client/src/generated/hosts.rs", "output Rust path")
		_ = fs.Parse(os.Args[2:])
		if err := runHosts(*out); err != nil {
			fmt.Fprintln(os.Stderr, "hosts:", err)
			os.Exit(1)
		}
	default:
		usage()
		os.Exit(2)
	}
}

func usage() {
	fmt.Fprintln(os.Stderr, `usage: rustport <inventory|fixtures|hosts> [flags]`)
}
