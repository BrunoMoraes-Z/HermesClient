//! Library toolbar logic without UI: loader filter chips from the instances present, sorting and
//! grouping (`LibraryConfig` in `config.toml`).

use std::cmp::Ordering;

use hermes_core::LoaderKind;
use hermes_store::{LibraryGroupBy, LibrarySort};

use crate::model::{Group, InstanceVm};

/// Loader chips to show: `None` = "All". One loader present → only its chip; two or more → "All"
/// plus one chip per loader present, in [`LoaderKind::ALL`] order (Vanilla, Fabric, Quilt, Forge,
/// NeoForge). No instances → nothing.
pub fn loader_chips(instances: &[InstanceVm]) -> Vec<Option<LoaderKind>> {
    let present: Vec<LoaderKind> =
        LoaderKind::ALL.into_iter().filter(|l| instances.iter().any(|i| i.loader == *l)).collect();
    match present.len() {
        0 => Vec::new(),
        1 => vec![Some(present[0])],
        _ => std::iter::once(None).chain(present.into_iter().map(Some)).collect(),
    }
}

/// The filter actually applied: a loader no instance uses any more falls back to "All".
pub fn effective_filter(selected: Option<LoaderKind>, chips: &[Option<LoaderKind>]) -> Option<LoaderKind> {
    selected.filter(|l| chips.contains(&Some(*l)) && chips.len() > 1)
}

/// Compares Minecraft versions numerically (`1.21.1` > `1.9`); non-numeric parts (snapshots,
/// `b1.7.3`) compare as text after the numbers.
pub fn compare_versions(a: &str, b: &str) -> Ordering {
    let key = |v: &str| -> (Vec<u64>, String) {
        let nums: Vec<u64> = v.split(['.', '-', '_']).map_while(|p| p.parse().ok()).collect();
        (nums, v.to_owned())
    };
    let (na, sa) = key(a);
    let (nb, sb) = key(b);
    // Releases (numeric) before oddities when both are numeric-less, then plain text.
    match (na.is_empty(), nb.is_empty()) {
        (false, true) => Ordering::Greater,
        (true, false) => Ordering::Less,
        _ => na.cmp(&nb).then_with(|| sa.cmp(&sb)),
    }
}

fn created(i: &InstanceVm) -> Option<i64> {
    i.config.as_ref().map(|c| c.instance.created.unix_timestamp())
}

/// Sorts in place. The name breaks ties, always A→Z, so the order is stable and predictable.
pub fn sort_instances(v: &mut [InstanceVm], sort: LibrarySort, descending: bool) {
    v.sort_by(|a, b| {
        let primary = match sort {
            LibrarySort::Name => Ordering::Equal,
            LibrarySort::LastPlayed => a.last_played_ts.cmp(&b.last_played_ts),
            LibrarySort::PlayTime => a.play_secs.unwrap_or(0).cmp(&b.play_secs.unwrap_or(0)),
            LibrarySort::Created => created(a).cmp(&created(b)),
            LibrarySort::GameVersion => compare_versions(&a.mc_version, &b.mc_version),
        };
        let by_name = || a.name.to_lowercase().cmp(&b.name.to_lowercase()).then_with(|| a.id.cmp(&b.id));
        match sort {
            LibrarySort::Name if descending => by_name().reverse(),
            LibrarySort::Name => by_name(),
            _ if descending => primary.reverse().then_with(by_name),
            _ => primary.then_with(by_name),
        }
    });
}

/// What a library section is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SectionKey {
    /// A user group (`""` = ungrouped): collapsible, accepts dropped cards.
    Group(String),
    Loader(LoaderKind),
    GameVersion(String),
    /// "Group by: None": one section without a header.
    All,
}

/// Splits the (already filtered and sorted) instances into sections. Members keep their order.
/// Empty user groups are kept (they are drop targets) unless `hide_empty`; other modes only list
/// what exists.
pub fn sections<'a>(
    visible: &'a [InstanceVm],
    groups: &[Group],
    by: LibraryGroupBy,
    hide_empty: bool,
) -> Vec<(SectionKey, Vec<&'a InstanceVm>)> {
    match by {
        LibraryGroupBy::None => vec![(SectionKey::All, visible.iter().collect())],
        LibraryGroupBy::Group => groups
            .iter()
            .map(|g| (SectionKey::Group(g.id.clone()), visible.iter().filter(|i| i.group == g.id).collect::<Vec<_>>()))
            .filter(|(k, m)| !m.is_empty() || !(hide_empty || matches!(k, SectionKey::Group(id) if id.is_empty())))
            .collect(),
        LibraryGroupBy::Loader => LoaderKind::ALL
            .into_iter()
            .map(|l| (SectionKey::Loader(l), visible.iter().filter(|i| i.loader == l).collect::<Vec<_>>()))
            .filter(|(_, m)| !m.is_empty())
            .collect(),
        LibraryGroupBy::GameVersion => {
            let mut versions: Vec<&str> = Vec::new();
            for i in visible {
                if !versions.contains(&i.mc_version.as_str()) {
                    versions.push(&i.mc_version);
                }
            }
            versions.sort_by(|a, b| compare_versions(b, a));
            versions
                .into_iter()
                .map(|v| {
                    (SectionKey::GameVersion(v.to_owned()), visible.iter().filter(|i| i.mc_version == v).collect())
                })
                .collect()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inst(id: &str, loader: LoaderKind, mc: &str) -> InstanceVm {
        let mut i = crate::mock::instances().remove(0);
        i.id = id.into();
        i.name = id.into();
        i.loader = loader;
        i.mc_version = mc.into();
        i.group = String::new();
        i.play_secs = None;
        i.last_played_ts = None;
        i.config = None;
        i
    }

    #[test]
    fn chips_follow_the_loaders_present() {
        assert!(loader_chips(&[]).is_empty());
        let only_vanilla = [inst("a", LoaderKind::Vanilla, "1.21.1"), inst("b", LoaderKind::Vanilla, "1.20.1")];
        assert_eq!(loader_chips(&only_vanilla), vec![Some(LoaderKind::Vanilla)], "one loader: no All");
        let mixed = [
            inst("a", LoaderKind::NeoForge, "1.21.1"),
            inst("b", LoaderKind::Vanilla, "1.21.1"),
            inst("c", LoaderKind::Fabric, "1.21.1"),
        ];
        assert_eq!(
            loader_chips(&mixed),
            vec![None, Some(LoaderKind::Vanilla), Some(LoaderKind::Fabric), Some(LoaderKind::NeoForge)]
        );
    }

    #[test]
    fn a_vanished_filter_falls_back_to_all() {
        let chips = vec![None, Some(LoaderKind::Vanilla), Some(LoaderKind::Fabric)];
        assert_eq!(effective_filter(Some(LoaderKind::Fabric), &chips), Some(LoaderKind::Fabric));
        assert_eq!(effective_filter(Some(LoaderKind::Forge), &chips), None);
        // A single chip is informative only: everything is shown.
        assert_eq!(effective_filter(Some(LoaderKind::Vanilla), &[Some(LoaderKind::Vanilla)]), None);
    }

    #[test]
    fn versions_compare_numerically() {
        assert_eq!(compare_versions("1.21.1", "1.9"), Ordering::Greater);
        assert_eq!(compare_versions("1.20.4", "1.20.10"), Ordering::Less);
        assert_eq!(compare_versions("1.21", "1.21.1"), Ordering::Less);
        assert_eq!(compare_versions("b1.7.3", "1.0"), Ordering::Less);
    }

    #[test]
    fn sorts_by_each_key_with_name_ties() {
        let mut v = vec![
            inst("Beta", LoaderKind::Vanilla, "1.20.1"),
            inst("alpha", LoaderKind::Vanilla, "1.21.1"),
            inst("Gamma", LoaderKind::Vanilla, "1.8.9"),
        ];
        v[0].play_secs = Some(10);
        v[2].play_secs = Some(500);
        v[0].last_played_ts = Some(100);
        v[1].last_played_ts = Some(300);
        let names = |v: &[InstanceVm]| v.iter().map(|i| i.name.clone()).collect::<Vec<_>>();
        sort_instances(&mut v, LibrarySort::Name, false);
        assert_eq!(names(&v), ["alpha", "Beta", "Gamma"]);
        sort_instances(&mut v, LibrarySort::Name, true);
        assert_eq!(names(&v), ["Gamma", "Beta", "alpha"]);
        sort_instances(&mut v, LibrarySort::PlayTime, true);
        assert_eq!(names(&v), ["Gamma", "Beta", "alpha"]);
        sort_instances(&mut v, LibrarySort::LastPlayed, true);
        assert_eq!(names(&v), ["alpha", "Beta", "Gamma"], "never played last");
        sort_instances(&mut v, LibrarySort::GameVersion, true);
        assert_eq!(names(&v), ["alpha", "Beta", "Gamma"]);
        sort_instances(&mut v, LibrarySort::GameVersion, false);
        assert_eq!(names(&v), ["Gamma", "Beta", "alpha"]);
        // Equal keys: by name, A→Z, in both directions.
        sort_instances(&mut v, LibrarySort::Created, true);
        assert_eq!(names(&v), ["alpha", "Beta", "Gamma"]);
    }

    #[test]
    fn groups_by_each_mode() {
        let mut v = vec![
            inst("a", LoaderKind::Fabric, "1.21.1"),
            inst("b", LoaderKind::Vanilla, "1.20.1"),
            inst("c", LoaderKind::Fabric, "1.20.1"),
        ];
        v[0].group = "tech".into();
        let groups = vec![
            Group { id: "tech".into(), name: "Tech".into(), collapsed: false },
            Group { id: "empty".into(), name: "Empty".into(), collapsed: false },
            Group { id: String::new(), name: String::new(), collapsed: false },
        ];
        let keys = |s: Vec<(SectionKey, Vec<&InstanceVm>)>| {
            s.into_iter().map(|(k, m)| (k, m.iter().map(|i| i.id.clone()).collect::<Vec<_>>())).collect::<Vec<_>>()
        };
        assert_eq!(
            keys(sections(&v, &groups, LibraryGroupBy::Group, false)),
            vec![
                (SectionKey::Group("tech".into()), vec!["a".to_owned()]),
                (SectionKey::Group("empty".into()), vec![]),
                (SectionKey::Group(String::new()), vec!["b".to_owned(), "c".to_owned()]),
            ]
        );
        assert_eq!(sections(&v, &groups, LibraryGroupBy::Group, true).len(), 2, "filtering hides empty groups");
        assert_eq!(
            keys(sections(&v, &groups, LibraryGroupBy::Loader, false)),
            vec![
                (SectionKey::Loader(LoaderKind::Vanilla), vec!["b".to_owned()]),
                (SectionKey::Loader(LoaderKind::Fabric), vec!["a".to_owned(), "c".to_owned()]),
            ]
        );
        assert_eq!(
            keys(sections(&v, &groups, LibraryGroupBy::GameVersion, false)),
            vec![
                (SectionKey::GameVersion("1.21.1".into()), vec!["a".to_owned()]),
                (SectionKey::GameVersion("1.20.1".into()), vec!["b".to_owned(), "c".to_owned()]),
            ]
        );
        assert_eq!(keys(sections(&v, &groups, LibraryGroupBy::None, false)).len(), 1);
    }
}
