// Compiled in an empty directory. The downloaded module is parser input only.
package main

import (
	"bytes"
	"encoding/json"
	"fmt"
	"go/ast"
	"go/build"
	"go/doc"
	"go/format"
	"go/parser"
	"go/token"
	"io/fs"
	"log"
	"os"
	"path/filepath"
	"strings"
)

type entry struct {
	Subdir, Symbol, Body string
}

func main() {
	log.SetFlags(0)
	root, module := os.Args[2], os.Args[3]
	encoder := json.NewEncoder(os.Stdout)
	err := filepath.WalkDir(root, func(path string, d fs.DirEntry, err error) error {
		if err != nil || !d.IsDir() {
			return err
		}
		subdir := ""
		if path != root {
			name := d.Name()
			if strings.HasPrefix(name, ".") || strings.HasPrefix(name, "_") || name == "vendor" || name == "testdata" {
				return filepath.SkipDir
			}
			if _, err := os.Stat(filepath.Join(path, "go.mod")); err == nil {
				return filepath.SkipDir
			} else if !os.IsNotExist(err) {
				return err
			}
			subdir = filepath.ToSlash(strings.TrimPrefix(path, root))
		}
		return extractPackage(encoder, path, module, subdir)
	})
	if err != nil {
		log.Fatal(err)
	}
}

func extractPackage(out *json.Encoder, dir, module, subdir string) error {
	files, err := os.ReadDir(dir)
	if err != nil {
		return err
	}
	fset := token.NewFileSet()
	var sources []*ast.File
	for _, file := range files {
		name := file.Name()
		if !file.Type().IsRegular() || !strings.HasSuffix(name, ".go") || strings.HasSuffix(name, "_test.go") {
			continue
		}
		match, err := build.Default.MatchFile(dir, name)
		if err != nil {
			return err
		}
		if !match {
			continue
		}
		src, err := parser.ParseFile(fset, filepath.Join(dir, name), nil, parser.ParseComments)
		if err != nil {
			return err
		}
		sources = append(sources, src)
	}
	if len(sources) == 0 {
		return nil
	}

	// go/doc filters private declarations and removes function bodies.
	p, err := doc.NewFromFiles(fset, sources, module+subdir)
	if err != nil {
		return err
	}
	if err := out.Encode(entry{subdir, "", fmt.Sprintf("package %s // import %q\n\n%s", p.Name, p.ImportPath, p.Doc)}); err != nil {
		return err
	}
	emit := func(symbol, comment string, decl ast.Decl) error {
		var buf bytes.Buffer
		if err := format.Node(&buf, fset, decl); err != nil {
			return err
		}
		return out.Encode(entry{subdir, symbol, buf.String() + "\n\n" + comment})
	}
	// go/doc attaches constructors and typed values to their type, while
	// pkg.go.dev uses package-level fragments for those declarations.
	for _, t := range p.Types {
		if err := emit(t.Name, t.Doc, t.Decl); err != nil {
			return err
		}
		for _, m := range t.Methods {
			if err := emit(t.Name+"."+m.Name, m.Doc, m.Decl); err != nil {
				return err
			}
		}
		p.Funcs = append(p.Funcs, t.Funcs...)
		p.Consts = append(p.Consts, t.Consts...)
		p.Vars = append(p.Vars, t.Vars...)
	}
	for _, f := range p.Funcs {
		if err := emit(f.Name, f.Doc, f.Decl); err != nil {
			return err
		}
	}
	for _, v := range append(p.Consts, p.Vars...) {
		var previous *ast.ValueSpec
		for _, spec := range v.Decl.Specs {
			// Keep enum output linear and retain the inherited expression for
			// constants with an implicit value in a grouped declaration.
			item := *spec.(*ast.ValueSpec)
			comment := strings.TrimSpace(v.Doc + "\n" + item.Doc.Text())
			item.Doc = nil
			if v.Decl.Tok == token.CONST && len(item.Values) == 0 && previous != nil {
				item.Type, item.Values = previous.Type, previous.Values
			}
			previous = &item
			decl := &ast.GenDecl{Tok: v.Decl.Tok, Specs: []ast.Spec{&item}}
			for _, id := range item.Names {
				if id.IsExported() {
					if err := emit(id.Name, comment, decl); err != nil {
						return err
					}
				}
			}
		}
	}
	return nil
}
