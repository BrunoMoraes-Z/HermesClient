//! Fluent resources: both locales define the same ids, and every id used in the code exists.

use std::collections::BTreeSet;

use hermes_platforms::FLUENT_RESOURCES;

fn ids(src: &str) -> BTreeSet<String> {
    src.lines()
        .filter(|l| !l.starts_with(' ') && !l.starts_with('#'))
        .filter_map(|l| l.split_once(" =").map(|(id, _)| id.trim().to_owned()))
        .filter(|id| !id.is_empty())
        .collect()
}

#[test]
fn locales_have_same_ids() {
    let sets: Vec<_> = FLUENT_RESOURCES.iter().map(|(tag, src)| (*tag, ids(src))).collect();
    assert_eq!(sets.len(), 2);
    assert_eq!(sets[0].1, sets[1].1, "{} and {} differ", sets[0].0, sets[1].0);
    assert!(sets[0].1.iter().all(|id| id.starts_with("platforms-")));
}

#[test]
fn ids_used_in_code_are_defined() {
    let defined = ids(FLUENT_RESOURCES[0].1);
    let src_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut used = BTreeSet::new();
    let mut stack = vec![src_dir];
    while let Some(dir) = stack.pop() {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                stack.push(p);
                continue;
            }
            let text = std::fs::read_to_string(&p).unwrap();
            for part in text.split('"').skip(1).step_by(2) {
                if part.starts_with("platforms-") && part.chars().all(|c| c.is_ascii_lowercase() || c == '-') {
                    used.insert(part.to_owned());
                }
            }
        }
    }
    assert!(!used.is_empty());
    let missing: Vec<_> = used.difference(&defined).collect();
    assert!(missing.is_empty(), "missing Fluent ids: {missing:?}");
}
