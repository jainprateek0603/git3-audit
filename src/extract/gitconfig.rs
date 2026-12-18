//! gitconfig → the whole file as a `GitConfig` region (config rules read keys
//! from it), plus one shell region per `[alias]` entry starting with `!`
//! (shell aliases, which can call removed commands).

use super::{Extracted, Lang, Region, SpanMap, Unit};

pub(super) fn extract(src: &str) -> Extracted {
    let mut units = vec![Unit {
        name: "file".into(),
        regions: vec![Region {
            lang: Lang::GitConfig,
            text: src.to_string(),
            map: SpanMap::identity(0),
            origin: String::new(),
            approx: false,
            degraded: false,
            new_session: true,
        }],
    }];
    let mut in_alias = false;
    let mut start = 0;
    for piece in src.split_inclusive('\n') {
        let line = piece.trim_end_matches(['\n', '\r']);
        let off = start;
        start += piece.len();
        let t = line.trim_start();
        if let Some(sect) = t.strip_prefix('[') {
            let name = sect.split([']', ' ', '"']).next().unwrap_or("");
            in_alias = name.eq_ignore_ascii_case("alias") && !t.contains('"');
            continue;
        }
        if !in_alias || t.starts_with('#') || t.starts_with(';') {
            continue;
        }
        let Some((key, value)) = t.split_once('=') else {
            continue;
        };
        let lead = value.len() - value.trim_start().len();
        let v = value.trim();
        let mut v_off = off + (line.len() - t.len()) + key.len() + 1 + lead;
        let body = match v.strip_prefix('"').and_then(|r| r.strip_suffix('"')) {
            Some(inner) => {
                v_off += 1;
                inner
            }
            None => strip_comment(v),
        };
        let Some(cmd) = body.strip_prefix('!') else {
            continue;
        };
        let escaped = cmd.contains('\\');
        let (text, map, approx) = if escaped {
            (unescape(cmd), SpanMap::Point(v_off + 1), true)
        } else {
            (cmd.to_string(), SpanMap::identity(v_off + 1), false)
        };
        units.push(Unit {
            name: format!("alias.{}", key.trim()),
            regions: vec![Region {
                lang: Lang::Sh,
                text,
                map,
                origin: format!("alias.{}", key.trim()),
                approx,
                degraded: false,
                new_session: true,
            }],
        });
    }
    Extracted {
        units,
        diags: Vec::new(),
    }
}

fn strip_comment(v: &str) -> &str {
    let cut = v.find(" #").or_else(|| v.find(" ;")).unwrap_or(v.len());
    v[..cut].trim_end()
}

fn unescape(s: &str) -> String {
    let mut out = String::new();
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            match it.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some(o) => out.push(o),
                None => {}
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_aliases_become_regions() {
        let src = "[core]\n\tcommentChar = auto\n[alias]\n\twc = whatchanged\n\tlg = !git log --oneline && git whatchanged # c\n\tq = \"!f() { git name-rev --stdin; }; f\"\n\te = \"!echo \\\"x\\\"\"\n[alias \"x\"]\n\tno = !git gc\n";
        let e = extract(src);
        assert_eq!(e.units[0].regions[0].lang, Lang::GitConfig);
        let names: Vec<_> = e.units[1..].iter().map(|u| u.name.as_str()).collect();
        assert_eq!(names, ["alias.lg", "alias.q", "alias.e"]);
        let lg = &e.units[1].regions[0];
        assert_eq!(lg.text, "git log --oneline && git whatchanged");
        let i = lg.text.find("whatchanged").unwrap();
        let f = lg.map.to_file_range(i..i + 11);
        assert_eq!(&src[f], "whatchanged");
        let q = &e.units[2].regions[0];
        let i = q.text.find("name-rev").unwrap();
        assert_eq!(&src[q.map.to_file_range(i..i + 8)], "name-rev");
        assert!(e.units[3].regions[0].approx, "escaped value is approximate");
        assert_eq!(e.units[3].regions[0].text, "echo \"x\"");
    }
}
