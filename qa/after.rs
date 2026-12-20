// Recheck the same on-disk files after Microsoft OneNote has opened them.
#[test]
#[ignore]
fn after_desktop_open() {
    use std::io::Write;
    let root = std::path::PathBuf::from(std::env::var_os("WPP_MATRIX").unwrap());
    let mut out = std::fs::File::create_new(root.join("reread.csv")).unwrap();
    writeln!(out, "case,read,section_order,content").unwrap();
    let mut failures = 0;
    let count = std::env::var("WPP_COUNT")
        .ok()
        .map(|x| x.parse::<usize>().unwrap())
        .unwrap_or(100);
    for n in 1..=count {
        let path = root.join(format!("WPP{n:03}/Open Notebook.onetoc2"));
        let mut read = "FAIL";
        let mut content = "SKIP";
        let mut order = "SKIP";
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut sections = crate::onenote::open(&path).unwrap().unwrap();
            read = "PASS";
            content = "FAIL";
            let mut expected = scenario(n);
            order = if expected
                .iter()
                .map(|s| &s.name)
                .eq(sections.iter().map(|s| &s.name))
            {
                "SAME"
            } else {
                "CHANGED"
            };
            expected.sort_by(|a, b| a.name.cmp(&b.name));
            sections.sort_by(|a, b| a.name.cmp(&b.name));
            validate_book(&expected, &sections);
            content = "PASS";
        }));
        writeln!(out, "WPP{n:03},{read},{order},{content}").unwrap();
        if r.is_err() {
            failures += 1;
            eprintln!("case {n} failed");
        }
    }
    assert_eq!(failures, 0);
}
