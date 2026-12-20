use super::Project;
use std::{fs, io::Write, process::Command};

#[test]
fn structured_queries_and_diffs() {
    let p = Project::new();
    p.file("a.json", r#"{"a/b":null,"same":1,"list":[1,2]}"#);
    p.file("b.json", r#"{"same":1,"list":[1,3]}"#);
    let d = p.run(&["jdiff", "a.json", "b.json"], 0);
    assert!(
        d.contains("/a~1b")
            && d.contains("null -> <absent>")
            && d.contains("/list/1")
            && !d.contains("same"),
        "{d}"
    );
    for (format, src, query, expected) in [
        (
            "yaml",
            "name: hello\n---\nname: world",
            ".name",
            "hello\nworld",
        ),
        ("toml", "[pkg]\nid=3", ".pkg.id", "3"),
        (
            "xml",
            "<doc><item a='ok'/><item a='b'/></doc>",
            ".doc.item[0][\"@a\"]",
            "ok",
        ),
        ("csv", "a,b\n1,\"two,three\"\n", ".[0].b", "two,three"),
    ] {
        let result = p.input(&["yq", "-r", "-p", format, query], src, 0);
        assert_eq!(result.replace("\r\n", "\n").trim(), expected);
    }
    p.input(&["yq", ".", "-p", "xml"], "<bad>", 2);
}

#[test]
fn yaml_aliases_resolve_and_malformed_streams_do_not_emit_partial_results() {
    let p = Project::new();
    let args = ["yq", "-p", "yaml", "-r", ".copy.value"];
    let input = "original: &record {value: '0012'}\ncopy: *record\n";
    assert_eq!(p.input(&args, input, 0).trim(), "0012");
    let invalid = format!("{input}---\ncopy: [\n");
    assert!(!p.input(&args, &invalid, 2).starts_with("0012\n"));
}

#[test]
fn tabular_operations() {
    let p = Project::new();
    p.file("a.csv", "id,name\n1,\"x,y\"\n2,z\n");
    p.file("b.csv", "id,name\n1,a\n1,b\n");
    assert_eq!(
        p.run(&["csv", "select", "name,id", "a.csv"], 0).trim(),
        "name,id\n\"x,y\",1\nz,2"
    );
    assert!(
        p.run(&["csv", "stats", "a.csv"], 0)
            .contains("id,0,2,1,2,1.5")
    );
    let j = p.run(&["csv", "join", "id", "a.csv", "b.csv"], 0);
    assert!(j.contains("right.name") && j.lines().count() == 3, "{j}");
    p.run(&["csv", "select", "none", "a.csv"], 2);
}

#[test]
fn code_and_discovery() {
    let p = Project::new();
    p.file("main.js","// console.log(fake)\nconst recieveCount = 1;\nif (ok) console.log( foo(1) );\nconsole.log(a,b);\n");
    p.file("deep/tiny.js", "x");
    let s = p.run(&["ast", "console.log($A)", "."], 0);
    assert!(
        s.contains("foo(1)") && !s.contains("fake") && !s.contains("a,b"),
        "{s}"
    );
    let t = p.run(&["typos", "main.js"], 1);
    assert!(t.contains("recieve") && t.contains("receive"), "{t}");
    let s = p.run(&["scc", "--top", "1"], 0);
    assert!(s.contains("1 branches main.js"), "{s}");
    let f = p.run(
        &[
            "files",
            "--min-size",
            "10",
            "--modified-within",
            "1d",
            "--depth",
            "1",
        ],
        0,
    );
    assert!(f.contains("main.js") && !f.contains("tiny.js"), "{f}");
    assert!(p.run(&["files", "--max-size", "1"], 0).contains("tiny.js"));
    p.run(&["files", "--modified-within", "3z"], 2);
}

#[test]
fn aggregate_and_check() {
    let p = Project::new();
    let data = "{\"x\":{\"y\":\"a\"}}\n{\"x\":{\"y\":\"b\"}}\n{\"x\":{\"y\":\"a\"}}\n";
    assert_eq!(
        p.input(&["logs", "--group-by", "x.y", "--top", "1"], data, 0)
            .trim(),
        "2 a"
    );
    assert!(
        p.run(&["verify", "--actions", "--plan"], 0)
            .contains("actionlint")
    );
    let s = p.run(
        &[
            "bench",
            "--runs",
            "2",
            "--warmup",
            "0",
            "--compare",
            "git --version",
            "git --version",
        ],
        0,
    );
    assert!(s.contains("#2 median") && s.contains("n=2"), "{s}");
    p.run(&["bench", "--runs", "0", "--compare", "git --version"], 2);
}

#[test]
fn documents() {
    let p = Project::new();
    for (file, member, text) in [
        (
            "book.docx",
            "word/document.xml",
            "<doc><p><t>auth</t><t>entication</t></p></doc>",
        ),
        (
            "slides.pptx",
            "ppt/slides/slide1.xml",
            "<p><t>authentication</t></p>",
        ),
        (
            "book.xlsx",
            "xl/sharedStrings.xml",
            "<si><t>authentication</t></si>",
        ),
        ("src.zip", "folder/a.txt", "authentication\n"),
    ] {
        let mut zip =
            zip::ZipWriter::new(fs::File::create(p.0.path().join("work").join(file)).unwrap());
        zip.start_file(member, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(text.as_bytes()).unwrap();
        zip.finish().unwrap();
    }
    let s = p.run(&["find", "--documents", "-l", "authentication"], 0);
    for file in ["book.docx", "slides.pptx", "book.xlsx", "src.zip"] {
        assert!(s.contains(file), "{s}")
    }
    assert!(
        p.run(&["find", "--documents", "authentication", "src.zip"], 0)
            .contains("folder/a.txt")
    );
}

#[test]
fn syntax_review() {
    let p = Project::new();
    let git = |args: &[&str]| {
        let o = Command::new("git")
            .current_dir(p.0.path().join("work"))
            .args(args)
            .output()
            .unwrap();
        assert!(o.status.success(), "{o:?}")
    };
    git(&["init"]);
    p.file("a.js", "const a = 'x y';\n");
    p.file("b.py", "if x:\n    foo()\nbar()\n");
    git(&["add", "."]);
    git(&[
        "-c",
        "user.name=Ye",
        "-c",
        "user.email=ye@example.invalid",
        "commit",
        "-m",
        "test",
    ]);
    p.file("a.js", "const a='x y';\n");
    p.file("b.py", "if x:\n    foo()\n    bar()\n");
    let s = p.run(&["review", "--syntax"], 0);
    assert!(
        s.contains("formatting only") && s.contains("+    bar()"),
        "{s}"
    );
    p.file("a.js", "const a='xy';\n");
    let s = p.run(&["review", "--syntax", "--patch", "a.js"], 0);
    assert!(s.contains("'xy'") && !s.contains("formatting only"), "{s}");
}

#[test]
fn pdf_text() {
    let p = Project::new();
    let mut pdf = String::from("%PDF-1.4\n");
    let stream = "BT /F1 12 Tf 10 100 Td (Authentication) Tj ET";
    let mut offsets = vec![];
    for object in [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>",
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
        &format!(
            "<< /Length {} >>\nstream\n{stream}\nendstream",
            stream.len()
        ),
    ] {
        offsets.push(pdf.len());
        pdf.push_str(&format!("{} 0 obj\n{object}\nendobj\n", offsets.len()));
    }
    let start = pdf.len();
    pdf.push_str("xref\n0 6\n0000000000 65535 f \n");
    for offset in offsets {
        pdf.push_str(&format!("{offset:010} 00000 n \n"))
    }
    pdf.push_str(&format!(
        "trailer\n<< /Root 1 0 R /Size 6 >>\nstartxref\n{start}\n%%EOF\n"
    ));
    p.file("sample.pdf", &pdf);
    assert!(
        p.run(
            &["find", "--documents", "-i", "authentication", "sample.pdf"],
            0
        )
        .contains("Authentication")
    );
}

#[test]
fn repeated_bindings_and_failures() {
    let p = Project::new();
    p.file("sample.py", "test(x, x)\ntest(x, y)\n");
    let out = p.run(&["ast", "test($A, $A)", "sample.py"], 0);
    assert!(
        out.contains("test(x, x)") && !out.contains("test(x, y)"),
        "{out}"
    );
    let out = p.run(
        &["bench", "--compare", "git not-a-ye-command", "--runs", "1"],
        1,
    );
    assert!(out.contains("command 1 failed"), "{out}");
    p.run(&["files", "--min-size", "50", "--max-size", "10"], 2);
    p.run(&["logs", "--top", "1"], 2);
}
