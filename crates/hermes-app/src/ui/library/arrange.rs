//! Library toolbar logic without UI: loader filter chips from the instances present, sorting and
//! grouping (`LibraryConfig` in `config.toml`).

use std::cmp::Ordering;

use hermes_core::LoaderKind;
use hermes_store::{LibraryGroupBy, LibrarySort};

use crate::model::{Group, InstanceVm};

/// What an instance runs: a Java loader, or Bedrock Edition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flavor {
    Java(LoaderKind),
    Bedrock,
}

impl Flavor {
    pub fn of(i: &InstanceVm) -> Self {
        if i.bedrock.is_some() { Self::Bedrock } else { Self::Java(i.loader) }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Java(l) => l.display_name(),
            Self::Bedrock => "Bedrock",
        }
    }

    fn all() -> impl Iterator<Item = Self> {
        LoaderKind::ALL.into_iter().map(Self::Java).chain([Self::Bedrock])
    }
}

/// Loader chips to show: `None` = "All". One loader present → only its chip; two or more → "All"
/// plus one chip per loader present, in [`LoaderKind::ALL`] order (Vanilla, Fabric, Quilt, Forge,
/// NeoForge), then Bedrock. No instances → nothing.
pub fn loader_chips(instances: &[InstanceVm]) -> Vec<Option<Flavor>> {
    let present: Vec<Flavor> = Flavor::all().filter(|f| instances.iter().any(|i| Flavor::of(i) == *f)).collect();
    match present.len() {
        0 => Vec::new(),
        1 => vec![Some(present[0])],
        _ => std::iter::once(None).chain(present.into_iter().map(Some)).collect(),
    }
}

/// The filter actually applied: a loader no instance uses any more falls back to "All".
pub fn effective_filter(selected: Option<Flavor>, chips: &[Option<Flavor>]) -> Option<Flavor> {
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
            // Bedrock numbers are a different scheme: the two editions never interleave.
            LibrarySort::GameVersion => (a.bedrock.is_none(), ())
                .cmp(&(b.bedrock.is_none(), ()))
                .then_with(|| compare_versions(&a.mc_version, &b.mc_version)),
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
    /// Every Bedrock instance ("group by loader" and "by version").
    Bedrock,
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
            .map(|l| (SectionKey::Loader(l), visible.iter().filter(|i| Flavor::of(i) == Flavor::Java(l)).collect()))
            .chain([(SectionKey::Bedrock, visible.iter().filter(|i| i.bedrock.is_some()).collect())])
            .filter(|(_, m): &(SectionKey, Vec<&InstanceVm>)| !m.is_empty())
            .collect(),
        LibraryGroupBy::GameVersion => {
            let mut versions: Vec<&str> = Vec::new();
            for i in visible.iter().filter(|i| i.bedrock.is_none()) {
                if !versions.contains(&i.mc_version.as_str()) {
                    versions.push(&i.mc_version);
                }
            }
            versions.sort_by(|a, b| compare_versions(b, a));
            versions
                .into_iter()
                .map(|v| {
                    let members = visible.iter().filter(|i| i.bedrock.is_none() && i.mc_version == v).collect();
                    (SectionKey::GameVersion(v.to_owned()), members)
                })
                .chain(
                    Some((SectionKey::Bedrock, visible.iter().filter(|i| i.bedrock.is_some()).collect::<Vec<_>>()))
                        .filter(|(_, m)| !m.is_empty()),
                )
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
        assert_eq!(loader_chips(&only_vanilla), vec![Some(Flavor::Java(LoaderKind::Vanilla))], "one loader: no All");
        let mixed = [
            inst("a", LoaderKind::NeoForge, "1.21.1"),
            inst("b", LoaderKind::Vanilla, "1.21.1"),
            inst("c", LoaderKind::Fabric, "1.21.1"),
        ];
        assert_eq!(
            loader_chips(&mixed),
            vec![
                None,
                Some(Flavor::Java(LoaderKind::Vanilla)),
                Some(Flavor::Java(LoaderKind::Fabric)),
                Some(Flavor::Java(LoaderKind::NeoForge))
            ]
        );
    }

    #[test]
    fn bedrock_is_its_own_flavor() {
        let mut bedrock = inst("b", LoaderKind::Vanilla, "26.71");
        bedrock.bedrock = Some(Default::default());
        let v = [inst("a", LoaderKind::Vanilla, "1.21.1"), bedrock];
        assert_eq!(loader_chips(&v), vec![None, Some(Flavor::Java(LoaderKind::Vanilla)), Some(Flavor::Bedrock)]);
        let by_loader = sections(&v, &[], LibraryGroupBy::Loader, false);
        assert_eq!(
            by_loader.iter().map(|(k, m)| (k.clone(), m.len())).collect::<Vec<_>>(),
            vec![(SectionKey::Loader(LoaderKind::Vanilla), 1), (SectionKey::Bedrock, 1),]
        );
        let by_version = sections(&v, &[], LibraryGroupBy::GameVersion, false);
        assert_eq!(by_version.last().map(|(k, _)| k.clone()), Some(SectionKey::Bedrock));
    }

    #[test]
    fn a_vanished_filter_falls_back_to_all() {
        let chips = vec![None, Some(Flavor::Java(LoaderKind::Vanilla)), Some(Flavor::Java(LoaderKind::Fabric))];
        assert_eq!(
            effective_filter(Some(Flavor::Java(LoaderKind::Fabric)), &chips),
            Some(Flavor::Java(LoaderKind::Fabric))
        );
        assert_eq!(effective_filter(Some(Flavor::Java(LoaderKind::Forge)), &chips), None);
        // A single chip is informative only: everything is shown.
        assert_eq!(
            effective_filter(Some(Flavor::Java(LoaderKind::Vanilla)), &[Some(Flavor::Java(LoaderKind::Vanilla))]),
            None
        );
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
