//! Static previews from local ODF data tables and DOCX chart caches.
use super::*;
use layout::attr;
use roxmltree::Node;

const CHART: &str = "urn:oasis:names:tc:opendocument:xmlns:chart:1.0";
const TABLE: &str = "urn:oasis:names:tc:opendocument:xmlns:table:1.0";
const COLORS: [u32; 8] = [
    0x4f81bd, 0xc0504d, 0x9bbb59, 0x8064a2, 0x4bacc6, 0xf79646, 0x33558b, 0x874646,
];
const W: i32 = 1200;
const H: i32 = 700;

fn label(n: Node) -> String {
    n.descendants()
        .filter(|n| n.is_text())
        .filter_map(|n| n.text())
        .flat_map(str::chars)
        .take(128)
        .collect::<String>()
        .trim()
        .to_owned()
}

pub fn preview(xml: &str) -> Option<Vec<u8>> {
    let doc = roxmltree::Document::parse_with_options(
        xml,
        roxmltree::ParsingOptions {
            nodes_limit: 50000,
            ..Default::default()
        },
    )
    .ok()?;
    let chart = doc
        .descendants()
        .find(|n| n.has_tag_name((CHART, "chart")))?;
    let class = attr(chart, "class")?;
    let pie = match class.rsplit(':').next()? {
        "circle" => true,
        "bar" | "line" => false,
        _ => return None,
    };
    if doc.descendants().any(|n| {
        n.has_tag_name((CHART, "chart-properties"))
            && ["stacked", "percentage", "logarithmic"]
                .iter()
                .any(|k| attr(n, k) == Some("true"))
    }) {
        return None;
    }
    let title = chart
        .children()
        .find(|n| n.has_tag_name((CHART, "title")))
        .map(label)
        .unwrap_or_default();
    let table = chart
        .children()
        .find(|n| n.has_tag_name((TABLE, "table")))?;
    let name = attr(table, "name")?;
    let mut rows: Vec<Vec<_>> = table
        .descendants()
        .filter(|n| n.has_tag_name((TABLE, "table-row")))
        .take(66)
        .map(|r| {
            r.children()
                .filter(|n| n.has_tag_name((TABLE, "table-cell")))
                .take(66)
                .collect()
        })
        .collect();
    let horizontal = chart
        .descendants()
        .find(|n| n.has_tag_name((CHART, "series")))
        .and_then(|n| attr(n, "values-cell-range-address"))
        .and_then(|s| s.split_once(':'))
        .is_some_and(|(_, end)| !end.replace('$', "").starts_with(".B"));
    if horizontal {
        let count = rows.first()?.len();
        if count > 65 || rows.iter().any(|r| r.len() != count) {
            return None;
        }
        rows = (0..count)
            .map(|i| rows.iter().map(|row| row[i]).collect())
            .collect();
    }
    if pie {
        for row in &mut rows {
            row.truncate(2);
        }
    }
    let (header, body) = rows.split_first()?;
    let series = header.len().checked_sub(1)?;
    if !(1..=8).contains(&series)
        || !(1..=64).contains(&body.len())
        || (pie && (series != 1 || body.len() > 8))
        || body.iter().any(|r| r.len() != header.len())
    {
        return None;
    }
    let mut sources = chart
        .descendants()
        .filter(|n| n.has_tag_name((CHART, "series")));
    for i in 0..series {
        let src = sources.next()?;
        let col = (b'B' + i as u8) as char;
        let range = attr(src, "values-cell-range-address")?.replace('$', "");
        if (if horizontal {
            let end = rows.len();
            let col = if end <= 26 {
                ((b'A' + end as u8 - 1) as char).to_string()
            } else {
                format!(
                    "{}{}",
                    (b'A' + ((end - 1) / 26 - 1) as u8) as char,
                    (b'A' + ((end - 1) % 26) as u8) as char
                )
            };
            range != format!("{name}.B{}:.{col}{}", i + 2, i + 2)
        } else {
            range != format!("{name}.{col}2:.{col}{}", rows.len())
        }) || attr(src, "class").is_some_and(|v| v != class)
        {
            return None;
        }
    }
    if !pie && sources.next().is_some() {
        return None;
    }
    let mut values = vec![];
    for row in body {
        for cell in &row[1..] {
            let v = attr(*cell, "value")?.parse::<f64>().ok()?;
            if !(0.0..=1e15).contains(&v) {
                return None;
            }
            values.push(v);
        }
    }
    let categories: Vec<_> = body.iter().map(|r| label(r[0])).collect();
    let legend = if pie {
        categories.clone()
    } else {
        header[1..].iter().copied().map(label).collect()
    };
    draw(
        &title,
        class.rsplit(':').next()?,
        &categories,
        &legend,
        &values,
    )
}

pub fn word(xml: &str) -> Option<Vec<u8>> {
    let doc = roxmltree::Document::parse_with_options(
        xml,
        roxmltree::ParsingOptions {
            nodes_limit: 50000,
            ..Default::default()
        },
    )
    .ok()?;
    let chart = doc.descendants().find(|n| {
        matches!(
            n.tag_name().name(),
            "pieChart" | "barChart" | "lineChart" | "areaChart"
        )
    })?;
    let kind = chart.tag_name().name().strip_suffix("Chart")?;
    let title = doc
        .descendants()
        .find(|n| n.tag_name().name() == "title")
        .map(label)
        .unwrap_or_default();
    let points = |s: Node, key: &str| -> Option<Vec<String>> {
        let root = s.children().find(|n| n.tag_name().name() == key)?;
        let mut pts = vec![];
        for p in root.descendants().filter(|n| n.tag_name().name() == "pt") {
            if pts.len() >= 64 || attr(p, "idx")?.parse::<usize>().ok()? != pts.len() {
                return None;
            }
            pts.push(
                p.children()
                    .find(|n| n.tag_name().name() == "v")?
                    .text()?
                    .chars()
                    .take(128)
                    .collect(),
            );
        }
        Some(pts)
    };
    let mut legend = vec![];
    let mut data = vec![];
    let mut cats = vec![];
    for s in chart.children().filter(|n| n.tag_name().name() == "ser") {
        if data.len() >= 8 {
            return None;
        }
        let series = points(s, "val")?
            .into_iter()
            .map(|v| v.parse::<f64>().ok())
            .collect::<Option<Vec<_>>>()?;
        if data.is_empty() {
            cats = points(s, "cat")
                .unwrap_or_else(|| (1..=series.len()).map(|i| i.to_string()).collect());
        }
        if cats.len() != series.len() {
            return None;
        }
        legend.push(
            points(s, "tx")
                .and_then(|v| v.into_iter().next())
                .unwrap_or_default(),
        );
        data.push(series);
    }
    if kind == "pie" {
        legend = cats.clone();
    }
    let values: Vec<_> = (0..cats.len())
        .flat_map(|i| data.iter().map(move |s| s[i]))
        .collect();
    draw(&title, kind, &cats, &legend, &values)
}

fn draw(
    title: &str,
    kind: &str,
    categories: &[String],
    legend: &[String],
    values: &[f64],
) -> Option<Vec<u8>> {
    if categories.is_empty()
        || legend.is_empty()
        || legend.len() > 8
        || values.iter().any(|v| !(0.0..=1e15).contains(v))
    {
        return None;
    }
    let pie = matches!(kind, "pie" | "circle");
    let series = if pie { 1 } else { legend.len() };
    if values.len() != series * categories.len() || (pie && values.len() > 8) {
        return None;
    }
    let peak = values.iter().copied().fold(0., f64::max);
    if peak < 1e-15 {
        return None;
    }
    unsafe {
        raster::png(W, H, |dc| {
            SetBkMode(dc, TRANSPARENT as _);
            SetTextColor(dc, rgb(0x364153));
            text(dc, title, 30, 22, W - 60, 41);
            if pie {
                let sum: f64 = values.iter().sum();
                let mut angle = 0.;
                let point = |rad: f64| {
                    (
                        W / 2 + (rad.sin() * 10000.).round() as i32,
                        337 - (rad.cos() * 10000.).round() as i32,
                    )
                };
                let old = SelectObject(dc, GetStockObject(WHITE_PEN));
                for (i, &v) in values.iter().enumerate() {
                    let (x, y) = point(angle);
                    angle += std::f64::consts::TAU * (v / sum);
                    let (end_x, end_y) = point(angle);
                    if (x, y) == (end_x, end_y) && v < sum * 0.5 {
                        continue;
                    }
                    let brush = CreateSolidBrush(rgb(COLORS[i]));
                    let prev = SelectObject(dc, brush);
                    Pie(dc, 340, 77, 860, 597, end_x, end_y, x, y);
                    SelectObject(dc, prev);
                    DeleteObject(brush);
                }
                SelectObject(dc, old);
            } else {
                let step = 10f64.powf((peak / 5.).log10().floor());
                let tick = (peak / 5. / step * 2.).ceil() * step / 2.;
                for i in 0..=5 {
                    let y = 550 - i * 90;
                    rect(dc, 100, y, 1060, 2, 0xdbe4ee);
                    let v = tick * i as f64;
                    let axis = if v == 0. || (0.001..10000.).contains(&v) {
                        format!("{v:.3}")
                            .trim_end_matches('0')
                            .trim_end_matches('.')
                            .to_owned()
                    } else {
                        format!("{v:.1e}")
                    };
                    text(dc, &axis, 4, y - 19, 92, 23);
                }
                let group = 1060 / categories.len() as i32;
                let bar = group * 4 / 5 / series as i32;
                for (i, category) in categories.iter().enumerate() {
                    let x = 100 + group * i as i32;
                    text(dc, category, x, 558, group, 24);
                    for j in 0..series {
                        let height = (values[i * series + j] / (5. * tick) * 450.).round() as i32;
                        if matches!(kind, "line" | "area") {
                            if i > 0 {
                                let prev = (values[(i - 1) * series + j] / (5. * tick) * 450.)
                                    .round() as i32;
                                let x = x + group / 2;
                                let pen = CreatePen(PS_SOLID, 4, rgb(COLORS[j]));
                                let old = SelectObject(dc, pen);
                                if kind == "area" {
                                    let brush = CreateSolidBrush(rgb(COLORS[j]));
                                    let prevbrush = SelectObject(dc, brush);
                                    let pts = [
                                        POINT {
                                            x: x - group,
                                            y: 550,
                                        },
                                        POINT {
                                            x: x - group,
                                            y: 550 - prev,
                                        },
                                        POINT { x, y: 550 - height },
                                        POINT { x, y: 550 },
                                    ];
                                    Polygon(dc, pts.as_ptr(), 4);
                                    SelectObject(dc, prevbrush);
                                    DeleteObject(brush);
                                } else {
                                    MoveToEx(dc, x - group, 550 - prev, null_mut());
                                    LineTo(dc, x, 550 - height);
                                }
                                SelectObject(dc, old);
                                DeleteObject(pen);
                            }
                            continue;
                        }
                        rect(
                            dc,
                            x + group / 10 + j as i32 * bar,
                            550 - height,
                            (bar - 3).max(1),
                            height,
                            COLORS[j],
                        );
                    }
                }
            }
            let slot = (1100 / legend.len() as i32).min(254);
            for (i, entry) in legend.iter().enumerate() {
                let x = (W - slot * legend.len() as i32) / 2 + i as i32 * slot;
                rect(dc, x + 8, 642, 22, 22, COLORS[i]);
                text(dc, entry, x + 33, 633, slot - 40, 25);
            }
        })
        .ok()
    }
}

unsafe fn rect(dc: HDC, x: i32, y: i32, w: i32, h: i32, color: u32) {
    let brush = CreateSolidBrush(rgb(color));
    FillRect(
        dc,
        &RECT {
            left: x,
            top: y,
            right: x + w,
            bottom: y + h,
        },
        brush,
    );
    DeleteObject(brush);
}
unsafe fn text(dc: HDC, s: &str, x: i32, y: i32, w: i32, size: i32) {
    let font = ui::font(size, 400, "Segoe UI");
    let old = SelectObject(dc, font);
    DrawTextW(
        dc,
        wide(s).as_ptr(),
        -1,
        &mut RECT {
            left: x,
            top: y,
            right: x + w,
            bottom: y + size + 14,
        },
        DT_CENTER | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX,
    );
    SelectObject(dc, old);
    DeleteObject(font);
}

#[test]
fn static_chart_previews() {
    let xml = r#"<chart:chart xmlns:chart="urn:oasis:names:tc:opendocument:xmlns:chart:1.0"
        xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0"
        xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" chart:class="chart:circle">
        <chart:title>Revenue</chart:title>
        <chart:plot-area><chart:series chart:values-cell-range-address="local-table.$B$2:.$B$3"/></chart:plot-area>
        <table:table table:name="local-table">
        <table:table-row><table:table-cell/><table:table-cell>Sales</table:table-cell></table:table-row>
        <table:table-row><table:table-cell>North</table:table-cell><table:table-cell office:value="3"/></table:table-row>
        <table:table-row><table:table-cell>South</table:table-cell><table:table-cell office:value="1"/></table:table-row>
        </table:table></chart:chart>"#;
    let mut canvas = pages::Canvas::new().unwrap();
    for class in ["circle", "bar"] {
        let png = preview(&xml.replace("circle", class)).unwrap();
        let p = pages::picture(png, false).unwrap();
        canvas
            .render_ops(&vec![pages::Op {
                x: 0,
                y: 0,
                w: W,
                h: H,
                kind: pages::Kind::Image(p),
            }])
            .unwrap();
        let count = |color: u32| {
            canvas
                .pixels()
                .chunks_exact(3)
                .filter(|p| *p == &color.to_le_bytes()[..3])
                .count()
        };
        assert!(count(COLORS[0]) > 20000);
        if class == "circle" {
            let ratio = count(COLORS[0]) as f64 / count(COLORS[1]) as f64;
            assert!((2.9..3.1).contains(&ratio), "pie area ratio {ratio}");
        }
    }
    assert!(preview(&xml.replace("circle", "radar")).is_none());
    assert!(preview(&xml.replace("local-table.$B$2", "external.$B$2")).is_none());
}

// SmartArt contains an optional drawing cache with positioned text and
// picture shapes. Resolve the cache's own media relationships, not the body's.
pub fn diagram(
    xml: &str,
    rels: &str,
    files: &std::collections::HashMap<String, Arc<[u8]>>,
) -> Option<Vec<u8>> {
    let doc = roxmltree::Document::parse(xml).ok()?;
    let links = roxmltree::Document::parse(rels).ok()?;
    let mut shapes = vec![];
    let (mut width, mut height) = (0, 0);
    for shape in doc
        .descendants()
        .filter(|n| n.tag_name().name() == "sp")
        .take(256)
    {
        let Some(tr) = shape.descendants().find(|n| n.tag_name().name() == "xfrm") else {
            continue;
        };
        let get = |name: &str, k: &str| {
            attr(tr.children().find(|n| n.tag_name().name() == name)?, k)?
                .parse::<i32>()
                .ok()
                .map(|v| v.clamp(0, 100000000))
        };
        let (x, y, w, h) = (
            get("off", "x")?,
            get("off", "y")?,
            get("ext", "cx")?,
            get("ext", "cy")?,
        );
        let picture = shape
            .descendants()
            .find(|n| n.tag_name().name() == "blip")
            .and_then(|n| attr(n, "embed"))
            .and_then(|id| {
                links.root_element().children().find(|n| {
                    attr(*n, "Id") == Some(id) && attr(*n, "TargetMode") != Some("External")
                })
            })
            .and_then(|n| attr(n, "Target"))
            .and_then(|p| p.strip_prefix("../media/"))
            .and_then(|p| files.get(&format!("word/media/{p}")));
        let title = shape
            .descendants()
            .filter(|n| n.tag_name().name() == "t")
            .filter_map(|n| n.text())
            .collect::<String>();
        if title.is_empty() && picture.is_none() {
            continue;
        }
        width = width.max(x + w);
        height = height.max(y + h);
        shapes.push((x, y, w, h, picture, title));
    }
    if width == 0 || height == 0 {
        return None;
    }
    let scale = |v: i32| ((v as i64 * 1400) / width.max(height) as i64) as i32;
    unsafe {
        raster::png(scale(width).max(1), scale(height).max(1), |dc| {
            SetBkMode(dc, TRANSPARENT as _);
            for (x, y, w, h, image, title) in shapes {
                let (x, y, w, h) = (scale(x), scale(y), scale(w), scale(h));
                if let Some(img) = image {
                    let _ = pages::draw_embedded(dc, img, x, y, w, h);
                }
                if !title.is_empty() {
                    let size = (h / 2).clamp(12, 56);
                    text(dc, &title, x, y + (h - size - 14) / 2, w, size);
                }
            }
        })
        .ok()
    }
}
