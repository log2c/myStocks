package main

import (
	"bytes"
	"encoding/json"
	"fmt"
	"go/ast"
	"go/parser"
	"go/printer"
	"go/token"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"runtime"
	"sort"
	"strings"
)

type inventoryDoc struct {
	Module    string        `json:"module"`
	GoVersion string        `json:"go_version"`
	GitCommit string        `json:"git_commit"`
	Packages  []packageInfo `json:"packages"`
}

type packageInfo struct {
	Path    string   `json:"path"`
	Name    string   `json:"name"`
	Files   []string `json:"files"`
	Symbols []symbol `json:"symbols"`
}

type symbol struct {
	Kind      string      `json:"kind"`
	Name      string      `json:"name"`
	File      string      `json:"file,omitempty"`
	Line      int         `json:"line,omitempty"`
	Signature string      `json:"signature,omitempty"`
	Receiver  string      `json:"receiver,omitempty"`
	Type      string      `json:"type,omitempty"`
	Value     string      `json:"value,omitempty"`
	Fields    []fieldInfo `json:"fields,omitempty"`
}

type fieldInfo struct {
	Name string `json:"name"`
	Type string `json:"type"`
	Tag  string `json:"tag,omitempty"`
}

func moduleRoot() (string, error) {
	wd, err := os.Getwd()
	if err != nil {
		return "", err
	}
	return filepath.Abs(filepath.Join(wd, "..", ".."))
}

func runInventory(outPath string) error {
	root, err := moduleRoot()
	if err != nil {
		return err
	}
	doc := inventoryDoc{
		Module:    "github.com/bensema/gotdx",
		GoVersion: runtime.Version(),
		GitCommit: inventoryCommit(root),
	}
	packages := []struct {
		path string
		dir  string
	}{
		{"github.com/bensema/gotdx", "."},
		{"github.com/bensema/gotdx/proto", "proto"},
		{"github.com/bensema/gotdx/types", "types"},
	}
	for _, pkg := range packages {
		info, err := scanPackage(root, pkg.path, pkg.dir)
		if err != nil {
			return err
		}
		doc.Packages = append(doc.Packages, info)
	}
	data, err := json.MarshalIndent(doc, "", "  ")
	if err != nil {
		return err
	}
	data = append(data, '\n')
	if err := os.MkdirAll(filepath.Dir(outPath), 0o755); err != nil {
		return err
	}
	if err := os.WriteFile(outPath, data, 0o644); err != nil {
		return err
	}
	fmt.Printf("wrote %s (%d packages)\n", outPath, len(doc.Packages))
	return nil
}

func scanPackage(root, importPath, relDir string) (packageInfo, error) {
	dir := filepath.Join(root, relDir)
	entries, err := os.ReadDir(dir)
	if err != nil {
		return packageInfo{}, err
	}
	info := packageInfo{Path: importPath}
	fset := token.NewFileSet()
	var files []*ast.File
	for _, entry := range entries {
		name := entry.Name()
		if entry.IsDir() || !strings.HasSuffix(name, ".go") || strings.HasSuffix(name, "_test.go") {
			continue
		}
		path := filepath.Join(dir, name)
		file, err := parser.ParseFile(fset, path, nil, parser.ParseComments)
		if err != nil {
			return packageInfo{}, err
		}
		files = append(files, file)
		rel := filepath.ToSlash(filepath.Join(relDir, name))
		info.Files = append(info.Files, rel)
		if info.Name == "" {
			info.Name = file.Name.Name
		}
	}
	sort.Strings(info.Files)
	for _, file := range files {
		rel := relativeName(root, fset, file)
		for _, decl := range file.Decls {
			switch decl := decl.(type) {
			case *ast.FuncDecl:
				if !decl.Name.IsExported() {
					continue
				}
				sig := nodeString(fset, decl.Type)
				pos := fset.Position(decl.Pos())
				if decl.Recv != nil && len(decl.Recv.List) > 0 {
					recv := receiverName(decl.Recv.List[0].Type)
					info.Symbols = append(info.Symbols, symbol{
						Kind: "method", Name: decl.Name.Name, Receiver: recv,
						Signature: sig, File: rel, Line: pos.Line,
					})
				} else {
					info.Symbols = append(info.Symbols, symbol{
						Kind: "func", Name: decl.Name.Name, Signature: sig,
						File: rel, Line: pos.Line,
					})
				}
			case *ast.GenDecl:
				if decl.Tok == token.CONST || decl.Tok == token.VAR {
					kind := "const"
					if decl.Tok == token.VAR {
						kind = "var"
					}
					iotaIndex := 0
					for _, spec := range decl.Specs {
						valueSpec, ok := spec.(*ast.ValueSpec)
						if !ok {
							continue
						}
						typeText := ""
						if valueSpec.Type != nil {
							typeText = nodeString(fset, valueSpec.Type)
						}
						valueText := ""
						if len(valueSpec.Values) > 0 {
							valueText = nodeString(fset, valueSpec.Values[0])
							valueText = strings.ReplaceAll(valueText, "iota", fmt.Sprintf("%d", iotaIndex))
						}
						for _, name := range valueSpec.Names {
							if !name.IsExported() {
								continue
							}
							pos := fset.Position(name.Pos())
							info.Symbols = append(info.Symbols, symbol{
								Kind: kind, Name: name.Name, Type: typeText,
								Value: valueText, File: rel, Line: pos.Line,
							})
						}
						iotaIndex++
					}
				} else if decl.Tok == token.TYPE {
					for _, spec := range decl.Specs {
						typeSpec, ok := spec.(*ast.TypeSpec)
						if !ok || !typeSpec.Name.IsExported() {
							continue
						}
						pos := fset.Position(typeSpec.Pos())
						s := symbol{
							Kind: "type", Name: typeSpec.Name.Name,
							Type: nodeString(fset, typeSpec.Type), File: rel, Line: pos.Line,
						}
						if st, ok := typeSpec.Type.(*ast.StructType); ok {
							for _, field := range st.Fields.List {
								tag := ""
								if field.Tag != nil {
									tag = field.Tag.Value
								}
								typeText := nodeString(fset, field.Type)
								if len(field.Names) == 0 {
									name := receiverName(field.Type)
									if ast.IsExported(name) {
										s.Fields = append(s.Fields, fieldInfo{Name: name, Type: typeText, Tag: tag})
									}
									continue
								}
								for _, name := range field.Names {
									if !name.IsExported() {
										continue
									}
									s.Fields = append(s.Fields, fieldInfo{Name: name.Name, Type: typeText, Tag: tag})
								}
							}
						}
						info.Symbols = append(info.Symbols, s)
					}
				}
			}
		}
	}
	sort.Slice(info.Symbols, func(i, j int) bool {
		a, b := info.Symbols[i], info.Symbols[j]
		if a.Kind != b.Kind {
			return a.Kind < b.Kind
		}
		if a.Receiver != b.Receiver {
			return a.Receiver < b.Receiver
		}
		return a.Name < b.Name
	})
	return info, nil
}

func nodeString(fset *token.FileSet, node any) string {
	var buf bytes.Buffer
	_ = printer.Fprint(&buf, fset, node)
	return buf.String()
}

func receiverName(expr ast.Expr) string {
	switch expr := expr.(type) {
	case *ast.StarExpr:
		return receiverName(expr.X)
	case *ast.Ident:
		return expr.Name
	case *ast.SelectorExpr:
		return expr.Sel.Name
	case *ast.IndexExpr:
		return receiverName(expr.X)
	case *ast.IndexListExpr:
		return receiverName(expr.X)
	default:
		return ""
	}
}

func relativeName(root string, fset *token.FileSet, file *ast.File) string {
	pos := fset.Position(file.Pos())
	rel, err := filepath.Rel(root, pos.Filename)
	if err != nil {
		return pos.Filename
	}
	return filepath.ToSlash(rel)
}

func gitCommit(root string) string {
	out, err := exec.Command("git", "-C", root, "rev-parse", "HEAD").Output()
	if err != nil {
		return "unknown"
	}
	return strings.TrimSpace(string(out))
}

var lockCommitPattern = regexp.MustCompile(`go_commit\s*=\s*"([0-9a-f]+)"`)

// inventoryCommit prefers the pinned upstream commit so the generated inventory
// is stable across Rust-only commits.
func inventoryCommit(root string) string {
	data, err := os.ReadFile(filepath.Join(root, "rust", "parity", "upstream.lock"))
	if err == nil {
		if match := lockCommitPattern.FindSubmatch(data); len(match) == 2 {
			return string(match[1])
		}
	}
	return gitCommit(root)
}
