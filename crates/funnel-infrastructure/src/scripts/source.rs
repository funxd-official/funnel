//! A script's text as a Go program, and Go's complaints about it in terms of
//! the script's own lines.

/// Packages a script can use without importing them: name, path, and
/// something in it to mention (Go refuses an import nobody uses).
const KNOWN: [(&str, &str, &str); 23] = [
    ("base64", "encoding/base64", "StdEncoding"),
    ("bytes", "bytes", "NewBuffer"),
    ("errors", "errors", "New"),
    ("fmt", "fmt", "Sprint"),
    ("hex", "encoding/hex", "EncodeToString"),
    ("hmac", "crypto/hmac", "New"),
    ("http", "net/http", "MethodGet"),
    ("io", "io", "EOF"),
    ("json", "encoding/json", "Marshal"),
    ("log", "log", "Println"),
    ("math", "math", "Abs"),
    ("md5", "crypto/md5", "New"),
    ("os", "os", "Getenv"),
    ("rand", "math/rand", "Intn"),
    ("regexp", "regexp", "MustCompile"),
    ("sha1", "crypto/sha1", "New"),
    ("sha256", "crypto/sha256", "New"),
    ("sha512", "crypto/sha512", "New"),
    ("sort", "sort", "Strings"),
    ("strconv", "strconv", "Itoa"),
    ("strings", "strings", "ToUpper"),
    ("time", "time", "Now"),
    ("url", "net/url", "QueryEscape"),
];

/// Lines at the top that are imports (or blank, or comments before one).
fn import_lines(code: &str) -> usize {
    let (mut end, mut inside) = (0, false);
    for (i, line) in code.lines().enumerate() {
        let t = line.trim();
        if inside {
            inside = !t.starts_with(')');
            end = i + 1;
        } else if t == "import" || t.starts_with("import ") || t.starts_with("import(") || t.starts_with("import\"") {
            inside = t.contains('(') && !t.contains(')');
            end = i + 1;
        } else if !(t.is_empty() || t.starts_with("//")) {
            break;
        }
    }
    end
}

/// The code uses `name.` as a package would be used.
fn mentions(code: &str, name: &str) -> bool {
    let part_of_name = |c: char| c.is_alphanumeric() || c == '_' || c == '.';
    code.match_indices(name).any(|(i, _)| {
        code[i + name.len()..].starts_with('.') && !code[..i].chars().next_back().is_some_and(part_of_name)
    })
}

/// The script imports a package of this name itself.
fn imports(header: &str, name: &str) -> bool {
    header.lines().any(|l| {
        let l = l.trim().trim_start_matches("import").trim_start_matches([' ', '(']);
        let mut parts = l.split('"');
        let alias = parts.next().unwrap_or_default().trim();
        let path = parts.next().unwrap_or_default();
        alias == name || (alias.is_empty() && path.rsplit('/').next() == Some(name))
    })
}

/// The whole `main.go`. `//line` makes Go count the script's own lines.
pub fn wrap(code: &str, file: &str) -> String {
    let code = code.replace("\r\n", "\n");
    let split = import_lines(&code);
    let lines: Vec<&str> = code.split('\n').collect();
    let header = lines[..split].join("\n");
    let body = lines[split..].join("\n");
    let mut out = String::from("package main\n\nimport \"funnelscript/pm\"\n");
    let mut uses = String::new();
    for (name, path, symbol) in KNOWN {
        if mentions(&body, name) && !imports(&header, name) {
            out.push_str(&format!("import \"{path}\"\n"));
            uses.push_str(&format!("var _ = {name}.{symbol}\n"));
        }
    }
    if split > 0 {
        out.push_str(&format!("//line {file}:1\n{header}\n"));
    }
    out.push_str(&format!(
        "//line main.go:1\n{uses}func main() {{ pm.Main({file:?}, script) }}\nfunc script() {{\n//line {file}:{}\n{body}\n}}\n",
        split + 1
    ));
    out
}

/// `line 3: undefined: x` for each of Go's messages about the script.
pub fn build_error(stderr: &str, file: &str) -> String {
    let marker = format!("{file}:");
    let mut lines: Vec<String> = Vec::new();
    for line in stderr.lines() {
        let Some(i) = line.find(&marker) else { continue };
        let mut parts = line[i + marker.len()..].splitn(3, ':');
        let number = parts.next().unwrap_or_default();
        let rest: Vec<&str> = parts.collect();
        let message = match rest.as_slice() {
            [column, message] if column.trim().parse::<u32>().is_ok() => message.trim().to_string(),
            other => other.join(":").trim().to_string(),
        };
        let message = if message.contains("no required module provides package") || message.contains("is not in std") {
            format!("{message} (scripts can only use Go's standard library)")
        } else {
            message
        };
        lines.push(format!("line {number}: {message}"));
    }
    if lines.is_empty() {
        let text: Vec<&str> = stderr.lines().filter(|l| !l.starts_with('#')).collect();
        return format!("Go couldn't build the script.\n{}", text.join("\n").trim());
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packages_are_imported_when_used() {
        let out = wrap(
            "fmt.Println(strings.ToUpper(\"a\"), myfmt.X, a.json.b)",
            "pre-request.go",
        );
        assert!(out.contains("import \"fmt\"\n") && out.contains("import \"strings\"\n"));
        assert!(!out.contains("encoding/json"));
        assert!(out.contains("//line pre-request.go:1\nfmt.Println"));
    }

    #[test]
    fn own_imports_win_and_lines_still_match() {
        let code = "import (\n\t\"crypto/rand\"\n\tstr \"strings\"\n)\n\nrand.Read(nil)";
        let out = wrap(code, "post-response.go");
        assert!(!out.contains("math/rand"));
        assert!(out.contains("//line post-response.go:1\nimport ("));
        assert!(out.contains("//line post-response.go:5\n\nrand.Read"), "{out}");
    }

    #[test]
    fn go_errors_name_the_scripts_lines() {
        let e = "# funnelscript\n./pre-request.go:3:2: undefined: x\npre-request.go:9:1: missing return\n";
        assert_eq!(
            build_error(e, "pre-request.go"),
            "line 3: undefined: x\nline 9: missing return"
        );
        assert!(build_error("go: no space left", "pre-request.go").contains("no space left"));
    }
}
