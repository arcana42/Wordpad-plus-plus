//! Small, static drawing groups in ODT. Keep these separate from pictures
//! and editable text frames, which have their own import paths.
use super::*;
use layout::{attr, Picture};
use roxmltree::Node;
use std::collections::HashMap;
enum Element {
    Lines(Vec<(i32, i32)>),
    Area(i32, i32, i32, i32, u32, bool),
}
fn len(n: Node, key: &str) -> Option<i32> {
    odt::length(attr(n, key)?, 0).map(|v| v.clamp(-31000, 31000))
}
pub fn group(g: Node, styles: &HashMap<(&str, &str), Node>) -> Option<Picture> {
    let mut elements = vec![];
    let (mut left, mut top, mut right, mut bottom) = (31000, 31000, -31000, -31000);
    for n in g.children().filter(Node::is_element).take(512) {
        let kind = n.tag_name().name();
        if kind == "line" {
            elements.push(Element::Lines(vec![
                (len(n, "x1")?, len(n, "y1")?),
                (len(n, "x2")?, len(n, "y2")?),
            ]));
            continue;
        }
        if !matches!(
            kind,
            "rect" | "ellipse" | "path" | "polyline" | "custom-shape"
        ) {
            continue;
        }
        let (Some(x), Some(y), Some(w), Some(h)) =
            (len(n, "x"), len(n, "y"), len(n, "width"), len(n, "height"))
        else {
            continue;
        };
        if w < 10 || h < 10 {
            continue;
        }
        let props = attr(n, "style-name")
            .and_then(|name| styles.get(&("graphic", name)))
            .and_then(|s| {
                s.children()
                    .find(|n| n.tag_name().name() == "graphic-properties")
            });
        if kind == "polyline" {
            let dims = attr(n, "viewBox")?
                .split_whitespace()
                .map(|n| n.parse::<f32>().ok())
                .collect::<Option<Vec<_>>>()?;
            if dims.len() != 4 || dims[2] <= 0. || dims[3] <= 0. {
                continue;
            }
            let points = attr(n, "points")?
                .split_whitespace()
                .take(512)
                .filter_map(|p| {
                    let (a, b) = p.split_once(',')?;
                    let tx = ((a.parse::<f32>().ok()? - dims[0]) / dims[2]).clamp(0., 1.);
                    let ty = ((b.parse::<f32>().ok()? - dims[1]) / dims[3]).clamp(0., 1.);
                    Some((x + (w as f32 * tx) as i32, y + (h as f32 * ty) as i32))
                })
                .collect();
            elements.push(Element::Lines(points));
        } else {
            let oval = kind == "ellipse"
                || (kind == "path"
                    && attr(n, "d")
                        .is_some_and(|s| s.contains('c') && s.contains('s') && s.ends_with('z')));
            if kind == "path" && !oval {
                continue;
            }
            let Some(color) = props
                .and_then(|p| attr(p, "fill-color"))
                .and_then(|s| s.strip_prefix('#'))
                .and_then(|s| u32::from_str_radix(s, 16).ok())
            else {
                continue;
            };
            elements.push(Element::Area(x, y, w, h, color, oval));
        }
        left = left.min(x);
        right = right.max(x + w);
        top = top.min(y);
        bottom = bottom.max(y + h);
    }
    let (w, h) = (right - left, bottom - top);
    if w <= 0 || h <= 0 {
        return None;
    }
    let scale = |v: i32| v * 1200 / w.max(h);
    let png = unsafe {
        raster::png(scale(w).max(1), scale(h).max(1), |dc| {
            for el in elements {
                match el {
                    Element::Lines(points) => {
                        let pts: Vec<_> = points
                            .into_iter()
                            .map(|(x, y)| POINT {
                                x: scale(x - left),
                                y: scale(y - top),
                            })
                            .collect();
                        if pts.len() > 1 {
                            Polyline(dc, pts.as_ptr(), pts.len() as i32);
                        }
                    }
                    Element::Area(x, y, w, h, color, oval) => {
                        let (x, y) = (scale(x - left), scale(y - top));
                        let brush = CreateSolidBrush(rgb(color));
                        let old = SelectObject(dc, brush);
                        let pen = SelectObject(dc, GetStockObject(NULL_PEN));
                        if oval {
                            Ellipse(dc, x, y, x + scale(w), y + scale(h));
                        } else {
                            Rectangle(dc, x, y, x + scale(w), y + scale(h));
                        }
                        SelectObject(dc, pen);
                        SelectObject(dc, old);
                        DeleteObject(brush);
                    }
                }
            }
        })
        .ok()?
    };
    Some(Picture {
        width: w.min(31000),
        height: h.min(31000),
        data: png.into(),
        y: 0,
        right: left > 3600,
        at: None,
        original: None,
    })
}
