//! Property tests for the round trip and the line diff.

use nisaba_core::{
    apply_line_diff, line_diff, parse, project, text_edits, OffsetUnit, PropValue, Props,
};
use proptest::prelude::*;

/// Strings that tend to break YAML, mixed with arbitrary ones.
fn tricky_string() -> impl Strategy<Value = String> {
    prop_oneof![
        3 => any::<String>().prop_map(|s| s.chars().take(24).collect()),
        2 => "[a-zA-Z0-9 _.:#/@&*!|>'\"%`\\[\\]{},?~=<-]{0,16}",
        2 => prop::sample::select(vec![
            "", " ", "yes", "No", "on", "OFF", "y", "n", "null", "Null", "~", "true", "False",
            "42", "-1", "+3", "0x1F", "0o17", "0b101", "1_000", "1e5", "1.5", ".5", "5.", ".inf",
            "-.inf", ".nan", "12:30", "1:2:3", "2026-12-10", "2026-12-10T09:00:00Z", "[[Alice]]",
            "[[Alice|A]]", "- item", "-", "--", "---", "...", "? q", ": x", "a: b", "a:b", "#tag",
            "a #b", "a#b", "&a", "*a", "!a", "|", ">", "%", "@", "`", "{}", "[]", "'", "\"",
            "line\nbreak", "tab\tx", "\u{feff}bom", "\u{85}", "\u{2028}", "trail ", " lead", "<<",
            "=", "\\", "\\n", "é", "😀", "a\u{0}b",
        ])
        .prop_map(str::to_string),
    ]
}

fn scalar() -> impl Strategy<Value = PropValue> {
    prop_oneof![
        4 => tricky_string().prop_map(PropValue::String),
        1 => any::<i64>().prop_map(PropValue::Int),
        1 => any::<f64>().prop_filter("NaN is not equal to itself", |f| !f.is_nan()).prop_map(PropValue::Float),
        1 => any::<bool>().prop_map(PropValue::Bool),
        1 => Just(PropValue::Null),
    ]
}

/// Values in the data model, without nested maps.
fn model_value() -> impl Strategy<Value = PropValue> {
    let list = prop::collection::vec(scalar(), 0..4).prop_map(PropValue::List);
    let nested = prop::collection::vec(
        prop_oneof![3 => scalar(), 1 => prop::collection::vec(scalar(), 0..3).prop_map(PropValue::List)],
        0..4,
    )
    .prop_map(PropValue::List);
    prop_oneof![4 => scalar(), 2 => list, 1 => nested]
}

fn props_of(value: impl Strategy<Value = PropValue>) -> impl Strategy<Value = Props> {
    let key = prop_oneof![
        3 => "[a-z_][a-z0-9_]{0,8}",
        1 => Just("id".to_string()),
        1 => tricky_string(),
    ];
    prop::collection::vec((key, value), 0..6).prop_map(|pairs| pairs.into_iter().collect())
}

/// Body text without CR: `parse` turns CRLF into LF, so bodies with CRLF are
/// outside the model.
fn body() -> impl Strategy<Value = String> {
    let line = prop_oneof![
        2 => any::<String>().prop_map(|s| s.chars().take(30).collect::<String>()),
        2 => prop::sample::select(vec![
            "---", "--- ", "...", "# Title", "a: b", "a: [", "id: x", "", "- [ ] task", "```", "\u{feff}",
            "text with [[Link]] and #tag",
        ])
        .prop_map(str::to_string),
    ];
    (prop::collection::vec(line, 0..8), any::<bool>()).prop_map(|(lines, trailing)| {
        let mut s = lines.join("\n");
        if trailing {
            s.push('\n');
        }
        s.replace('\r', "")
    })
}

/// A JSON tree that contains at least one map, written as JSON text (JSON is
/// valid YAML). Used to make `PropValue::Yaml` values.
fn json_with_map() -> impl Strategy<Value = String> {
    fn json_string(s: &str) -> String {
        let mut out = String::from("\"");
        for c in s.chars() {
            match c {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                c if (c as u32) < 0x20
                    || c == '\u{7f}'
                    || c == '\u{85}'
                    || c == '\u{2028}'
                    || c == '\u{2029}'
                    || c == '\u{feff}'
                    || ('\u{80}'..='\u{9f}').contains(&c)
                    || matches!(c, '\u{fffe}' | '\u{ffff}') =>
                {
                    out.push_str(&format!("\\u{:04x}", c as u32))
                }
                c => out.push(c),
            }
        }
        out.push('"');
        out
    }
    let leaf = prop_oneof![
        tricky_string().prop_map(|s| json_string(&s)),
        any::<i32>().prop_map(|i| i.to_string()),
        any::<bool>().prop_map(|b| b.to_string()),
        Just("null".to_string()),
    ];
    let tree = leaf.prop_recursive(3, 16, 4, move |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..4).prop_map(|v| format!("[{}]", v.join(", "))),
            prop::collection::vec(("[a-z]{1,4}", inner), 0..4).prop_map(|v| {
                let mut seen = std::collections::HashSet::new();
                let entries: Vec<_> = v
                    .into_iter()
                    .filter(|(k, _)| seen.insert(k.clone()))
                    .map(|(k, v)| format!("{}: {v}", json_string(&k)))
                    .collect();
                format!("{{{}}}", entries.join(", "))
            }),
        ]
    });
    prop_oneof![
        prop::collection::vec(("[a-z]{1,4}", tree.clone()), 0..4).prop_map(|v| {
            let mut seen = std::collections::HashSet::new();
            let entries: Vec<_> = v
                .into_iter()
                .filter(|(k, _)| seen.insert(k.clone()))
                .map(|(k, v)| format!("\"{k}\": {v}"))
                .collect();
            format!("{{{}}}", entries.join(", "))
        }),
        tree.prop_map(|t| format!("[{{\"k\": {t}}}]")),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2000))]

    /// parse(project(p, b)) == (p, b) for every value in the model.
    #[test]
    fn parse_project_round_trip(props in props_of(model_value()), body in body()) {
        let text = project(&props, &body);
        let back = parse(&text);
        // With no properties, a body that starts like a broken frontmatter
        // block, such as `---` / `a` / `---`, reads back the same but with `error` set.
        if !props.is_empty() {
            prop_assert_eq!(&back.error, &None, "text: {:?}", text);
        }
        prop_assert_eq!(&back.props, &props, "text: {:?}", text);
        prop_assert_eq!(&back.body, &body, "text: {:?}", text);
        // Echo: writing what we read gives the same bytes.
        prop_assert_eq!(project(&back.props, &back.body), text);
    }

    /// Nested YAML values settle after one projection and then echo unchanged.
    #[test]
    fn yaml_values_are_stable(json in json_with_map(), body in body()) {
        let mut props = Props::new();
        props.insert("id".into(), PropValue::String("x".into()));
        props.insert("meta".into(), PropValue::Yaml(json.clone()));
        let first = project(&props, &body);
        let p1 = parse(&first);
        prop_assert_eq!(&p1.error, &None, "json: {} text: {:?}", json, first);
        prop_assert!(matches!(p1.props["meta"], PropValue::Yaml(_)), "json: {} text: {:?}", json, first);
        let second = project(&p1.props, &p1.body);
        prop_assert_eq!(&second, &first);
        let p2 = parse(&second);
        prop_assert_eq!(p2.props, p1.props);
        prop_assert_eq!(p2.body, body);
    }

    /// Any input: parse never panics, and once projected, the file echoes unchanged.
    #[test]
    fn projection_is_a_fixed_point(input in body(), crlf in any::<bool>()) {
        let input = if crlf { input.replace('\n', "\r\n") } else { input };
        let p = parse(&input);
        let once = project(&p.props, &p.body);
        let q = parse(&once);
        prop_assert_eq!(&q.props, &p.props);
        prop_assert_eq!(&q.body, &p.body);
        prop_assert_eq!(project(&q.props, &q.body), once);
    }

    /// Same, for inputs that look like real frontmatter.
    #[test]
    fn frontmatter_like_inputs_echo(lines in prop::collection::vec(prop::sample::select(vec![
        "id: abc", "title: Hello", "tags: [a, b]", "tags:", "  - x", "  - \"[[Y]]\"", "n: 1", "f: 1.50",
        "b: yes", "d: 2026-12-10", "m:", "  k: v", "e:", "q: 'single'", "# comment", "s: \"two\\nlines\"",
        "x: |", "  block", "z: >-", "  folded", "", "bad: [",
    ]), 0..8), body in body()) {
        let input = format!("---\n{}\n---\n{body}", lines.join("\n"));
        let p = parse(&input);
        let once = project(&p.props, &p.body);
        let q = parse(&once);
        if p.error.is_none() && !p.props.is_empty() {
            prop_assert_eq!(&q.error, &None, "input {:?} once {:?}", input, once);
        }
        prop_assert_eq!(&q.props, &p.props);
        prop_assert_eq!(&q.body, &p.body);
        prop_assert_eq!(project(&q.props, &q.body), once);
    }

    /// apply_line_diff(old, line_diff(old, new)) == new.
    #[test]
    fn line_diff_applies(old in body(), new in body()) {
        let edits = line_diff(&old, &new);
        prop_assert_eq!(apply_line_diff(&old, &edits), new.clone());
        // Edits are sorted, do not overlap and do not touch (touching ones are merged).
        for pair in edits.windows(2) {
            prop_assert!(pair[0].start_line + pair[0].delete_lines < pair[1].start_line);
        }
        // Offset edits in UTF-8 give the same result.
        let mut s = old.clone();
        for e in text_edits(&old, &new, OffsetUnit::Utf8).iter().rev() {
            s.replace_range(e.pos..e.pos + e.delete, &e.insert);
        }
        prop_assert_eq!(s, new);
    }

    /// Small alphabet, so lines repeat and the diff has to line them up.
    #[test]
    fn line_diff_applies_with_repeats(
        old in prop::collection::vec(prop::sample::select(vec!["a", "b", "c", "", "a b"]), 0..30),
        new in prop::collection::vec(prop::sample::select(vec!["a", "b", "c", "", "d"]), 0..30),
        old_nl in any::<bool>(),
        new_nl in any::<bool>(),
    ) {
        let old = old.join("\n") + if old_nl { "\n" } else { "" };
        let new = new.join("\n") + if new_nl { "\n" } else { "" };
        prop_assert_eq!(apply_line_diff(&old, &line_diff(&old, &new)), new);
    }
}
