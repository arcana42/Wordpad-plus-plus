// Included in onenote_write::tests so we can reuse the project's fixtures and checks.
fn scenario(seed: usize) -> Vec<Section> {
    let langs = [
        "東京の記録",
        "München & Zürich",
        "القاهرة",
        "Αθήνα",
        "हिन्दी",
        "Київ",
        "Cuenca 🌙",
    ];
    let topics = ["Survey", "Readings", "Inventory", "Review", "Notes"];
    (0..3 + seed % 3)
        .map(|s| {
            let name = match s {
                0 => format!("Survey {seed:03}"),
                1 => format!("Lab {seed:03}"),
                2 => format!("Archive › Field {seed:03}"),
                3 => format!("Archive › Review {seed:03}"),
                _ => format!("Archive › North › Notes {seed:03}"),
            };
            let pages = (0..3 + (seed / 3 + s) % 4)
                .map(|i| {
                    let t = seed * 31 + s * 7 + i;
                    let mut page = rich_page();
                    page.title = format!("{} {seed:03}-{s}-{i}", topics[s]);
                    page.level = [1, 2, 3, 1, 2, 1][i];
                    let note = format!(
                        "Log {seed:03}-{s}-{i} • {} • {}°C",
                        langs[t % langs.len()],
                        t % 39
                    );
                    page.blocks.insert(0, para(&note));
                    let mut table = Table {
                        widths: vec![1440; 2 + t % 3],
                        rows: vec![],
                    };
                    for r in 0..(3 + t % 6) {
                        table.rows.push(
                            (0..table.widths.len())
                                .map(|c| {
                                    let mut cell = Paragraph::default();
                                    cell.runs.push((
                                        Font::default(),
                                        format!("R{r}C{c} = {}", t + r * 23 + c * 17),
                                    ));
                                    vec![cell]
                                })
                                .collect(),
                        );
                    }
                    page.blocks.push(Block::Table(table));
                    page.blocks.push(para(&format!(
                        "End {seed:03}/{s}/{i} {}",
                        "long text "
                            .repeat(if t % 41 == 0 { 410 } else { 1 + t % 9 })
                            .trim()
                    )));
                    page
                })
                .collect();
            Section {
                name,
                color: Some([0x91BAAE, 0x8AA8E4, 0xDC8F90, 0x95B9CE, 0xDBAD70][s]),
                pages,
            }
        })
        .collect()
}

fn validate_book(expected: &[Section], actual: &[Section]) {
    assert_eq!(expected.len(), actual.len(), "section count");
    for (a, b) in expected.iter().zip(actual) {
        assert_eq!(a.name, b.name);
        assert_eq!(a.color, b.color);
        assert_eq!(a.pages.len(), b.pages.len());
        for (left, right) in a.pages.iter().zip(&b.pages) {
            assert_eq!(left.title, right.title);
            assert_eq!(left.level, right.level);
            let mut checked = right.clone();
            checked.title = "Rich".into(); // the fixture checks that literal. Real title checked above.
            check_rich(&checked);
            let read = texts(&right.blocks);
            let want = texts(&left.blocks);
            assert!(
                read.ends_with(&want),
                "Text mismatch on {}: lengths {} / {}, first missing text: {:?}",
                right.title,
                read.len(),
                want.len(),
                want.iter()
                    .find(|s| !read.contains(s))
                    .map(|s| s.chars().take(60).collect::<String>())
            );
            let dims = |p: &Page| {
                p.blocks
                    .iter()
                    .filter_map(|b| match b {
                        Block::Table(t) => Some((t.rows.len(), t.widths.len())),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
            };
            assert_eq!(dims(left), dims(right));
            assert!(right.blocks.iter().any(|b| matches!(b,Block::Para(p) if p.runs.iter().any(|(f,_)| f.attachment.as_ref().and_then(|a|package_native(&a.data)).and_then(|n|package_parts(&n))==Some(("plan.txt".into(),b"step one".to_vec()))))));
        }
    }
}

#[test]
#[ignore]
fn notebook_matrix() {
    use std::io::Write;
    let out = std::path::PathBuf::from(
        std::env::var_os("WPP_MATRIX").expect("set WPP_MATRIX to a new directory"),
    );
    std::fs::create_dir(&out).unwrap();
    let count = std::env::var("WPP_COUNT")
        .ok()
        .map(|x| x.parse::<usize>().unwrap())
        .unwrap_or(100);
    let mut log = std::fs::File::create(out.join("matrix.csv")).unwrap();
    writeln!(log, "case,format,sections,pages,write,read,content").unwrap();
    let mut failures = 0;
    for pkg in [false, true] {
        for n in 1..=count {
            let seed = if pkg { 100 + n } else { n };
            let sections = scenario(seed);
            let pages = sections.iter().map(|s| s.pages.len()).sum::<usize>();
            let kind = if pkg { "onepkg" } else { "onetoc2" };
            let mut write = "FAIL";
            let mut read = "SKIP";
            let mut content = "SKIP";
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let path = out.join(format!("WPP{seed:03}.{kind}"));
                let opened = if pkg {
                    save_package(&path, &sections).unwrap();
                    path
                } else {
                    save_notebook(&path, &sections).unwrap()
                };
                assert!(opened.metadata().unwrap().len() > 1024);
                write = "PASS";
                read = "FAIL";
                let back = crate::onenote::open(&opened).unwrap().unwrap();
                read = "PASS";
                content = "FAIL";
                validate_book(&sections, &back);
                content = "PASS";
            }));
            writeln!(
                log,
                "WPP{seed:03},{kind},{},{pages},{write},{read},{content}",
                sections.len()
            )
            .unwrap();
            if result.is_err() {
                failures += 1;
                eprintln!("case {seed} failed");
            }
        }
    }
    assert_eq!(failures, 0);
}
