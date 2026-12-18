//! No `mut` bindings. A rare exception needs `// no-mut: <reason>` on the same line or the line above.
//! `&mut` types and `&mut self` are fine. Code inside macro calls is not checked.

mod common;

use syn::visit::{self, Visit};

/// Collects the line of each `mut` binding: `let mut`, `mut` parameters and patterns, and `mut self`.
#[derive(Default)]
struct Finder {
    lines: Vec<usize>,
}

impl<'ast> Visit<'ast> for Finder {
    fn visit_pat_ident(&mut self, i: &'ast syn::PatIdent) {
        if let (Some(m), None) = (&i.mutability, &i.by_ref) {
            self.lines.push(m.span.start().line);
        }
        visit::visit_pat_ident(self, i);
    }

    fn visit_receiver(&mut self, i: &'ast syn::Receiver) {
        if let Some(m) = &i.mutability {
            self.lines.push(m.span.start().line);
        }
        visit::visit_receiver(self, i);
    }
}

fn marked(line: &str) -> bool {
    line.split_once("// no-mut:").is_some_and(|(_, reason)| !reason.trim().is_empty())
}

/// The 1-based lines of `src` with a `mut` binding and no marker on that line or the line above.
fn unmarked(src: &str) -> Result<Vec<usize>, syn::Error> {
    let file = syn::parse_file(src)?;
    let mut finder = Finder::default(); // no-mut: the visitor collects into itself
    finder.visit_file(&file);
    let text: Vec<&str> = src.lines().collect();
    let at = |n: usize| text.get(n.wrapping_sub(1)).copied().unwrap_or("");
    let mut lines: Vec<usize> = finder.lines.into_iter().filter(|&n| !marked(at(n)) && !marked(at(n - 1))).collect(); // no-mut: sorted in place
    lines.sort_unstable();
    lines.dedup();
    Ok(lines)
}

#[test]
fn no_mut_bindings_in_the_workspace() {
    let crates = common::root().join("crates");
    let found: Vec<String> = std::fs::read_dir(&crates)
        .unwrap()
        .filter_map(Result::ok)
        .flat_map(|c| ["src", "tests"].map(|d| c.path().join(d)))
        .flat_map(|d| common::rust_files(&d))
        .flat_map(|path| {
            let src = std::fs::read_to_string(&path).unwrap();
            let lines = unmarked(&src).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            let shown = path.strip_prefix(&crates).unwrap_or(&path).display().to_string();
            lines
                .into_iter()
                .map(move |n| format!("crates/{shown}:{n}: {}", src.lines().nth(n - 1).unwrap_or("").trim()))
        })
        .collect();
    assert!(
        found.is_empty(),
        "A `mut` binding needs a rewrite or a `// no-mut: <reason>` marker:\n{}",
        found.join("\n")
    );
}

#[test]
fn the_rule_flags_bindings_and_skips_references_and_marked_lines() {
    let src = "fn f(mut a: u8, b: &mut u8) {\n\
               let mut c = 1;\n\
               let d = &mut c;\n\
               // no-mut: the loop needs it\n\
               let mut e = 2;\n\
               let (mut h, i) = (1, 2);\n\
               let mut g = 3; // no-mut: same line\n\
               let ref mut j = 4;\n\
               // no-mut:\n\
               let mut k = 5;\n\
               }\n\
               struct S;\n\
               impl S { fn m(mut self) {} fn n(&mut self) {} }\n";
    assert_eq!(unmarked(src).unwrap(), [1, 2, 6, 10, 13]);
}
