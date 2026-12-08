//! Platform-neutral dependency walk shared by instance content (Modrinth/CurseForge) and local
//! server plugins/mods (Modrinth/Hangar/CurseForge).
//!
//! The walk is breadth-first with a visited set (cycles and diamonds resolve once) and a hard cap
//! ([`MAX_DEPENDENCIES`]). Dependencies already installed (same project, or the same file as
//! decided by [`InstalledSet::has_version`]) are skipped. A dependency with no usable version
//! does not fail the walk: it is reported in [`DepPlan::unavailable`]. Optional dependencies are
//! only listed; embedded ones are ignored; installed projects declared incompatible are reported.
//! Dependencies that only point to an external site (no platform project) are reported in
//! [`DepPlan::external`].
//!
//! No I/O here: the platform calls are behind [`DepSource`].

use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;

/// Hard cap on the dependency walk (a malicious or broken graph must not loop forever).
pub const MAX_DEPENDENCIES: usize = 64;

/// How a version relates to another project.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DepKind {
    Required,
    Optional,
    Incompatible,
    /// Bundled in the file (jar-in-jar), or anything else that needs no download.
    Embedded,
}

/// A dependency to resolve: a project (newest compatible version) or a pinned version.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DepRef {
    pub project: Option<String>,
    pub version: Option<String>,
}

impl DepRef {
    pub fn project(id: impl Into<String>) -> Self {
        Self { project: Some(id.into()), version: None }
    }
}

/// A dependency hosted outside the platform (a download page): cannot be installed
/// automatically.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalDep {
    pub name: String,
    pub url: String,
    pub required: bool,
}

/// A version as seen by the walk.
pub trait DepVersion {
    fn project_id(&self) -> &str;
    /// Platform dependencies (kind + reference).
    fn dependency_refs(&self) -> Vec<(DepKind, DepRef)>;
    /// Dependencies hosted outside the platform.
    fn external_dependencies(&self) -> Vec<ExternalDep> {
        Vec::new()
    }
}

/// What is already installed where the content goes.
pub trait InstalledSet<V> {
    /// A project with this id (or, for name-based platforms, this name) is installed.
    fn has_project(&self, project_id: &str) -> bool;
    /// The version's project, or the exact file, is installed.
    fn has_version(&self, v: &V) -> bool;
    /// `v` declares `project_id` incompatible: is that project installed?
    fn conflicts(&self, v: &V, project_id: &str) -> bool {
        let _ = v;
        self.has_project(project_id)
    }
    /// Something called `name` is installed (external dependencies).
    fn has_name(&self, name: &str) -> bool {
        let _ = name;
        false
    }
}

/// Where the walk gets versions and titles from.
pub trait DepSource: Sync {
    type Version: DepVersion + Clone + Send + Sync;
    type Error: Send;

    /// The version to install for the reference (the pinned version, else the newest compatible
    /// one); `None` when nothing is usable.
    fn fetch(&self, dep: &DepRef) -> impl Future<Output = Result<Option<Self::Version>, Self::Error>> + Send;

    /// "Not found" errors are treated as "no usable version" for dependencies.
    fn is_not_found(e: &Self::Error) -> bool;

    /// Project titles by id (best effort: failures are the source's to log).
    fn titles(&self, ids: &[String]) -> impl Future<Output = HashMap<String, String>> + Send;
}

/// How to walk.
#[derive(Debug, Clone, Copy)]
pub struct WalkSpec {
    /// Follow `required` dependencies.
    pub walk_dependencies: bool,
    /// The first root is the content the user picked: it is installed even when present (a
    /// reinstall), and having no usable version fails the walk. Otherwise every root is treated
    /// like a dependency (skipped when installed, reported when unavailable).
    pub first_is_target: bool,
}

impl Default for WalkSpec {
    fn default() -> Self {
        Self { walk_dependencies: true, first_is_target: true }
    }
}

/// The result of a walk.
#[derive(Debug, Clone)]
pub struct DepPlan<V> {
    /// Versions to download: the picked project first (when [`WalkSpec::first_is_target`]),
    /// then the dependencies in breadth-first order.
    pub versions: Vec<V>,
    /// Project id → title (best effort; ids are shown when the lookup failed).
    pub titles: HashMap<String, String>,
    /// Dependencies already installed (project ids), not downloaded again.
    pub already_installed: Vec<String>,
    /// Required dependencies with no usable version (project ids, or version ids when the
    /// dependency named only a version).
    pub unavailable: Vec<String>,
    /// Installed projects the new content declares incompatible.
    pub incompatible: Vec<String>,
    /// Optional dependencies that are not installed nor planned (project ids).
    pub optional: Vec<String>,
    /// Dependencies hosted outside the platform that are not installed.
    pub external: Vec<ExternalDep>,
    /// The walk stopped at [`MAX_DEPENDENCIES`].
    pub truncated: bool,
}

impl<V> Default for DepPlan<V> {
    fn default() -> Self {
        Self {
            versions: Vec::new(),
            titles: HashMap::new(),
            already_installed: Vec::new(),
            unavailable: Vec::new(),
            incompatible: Vec::new(),
            optional: Vec::new(),
            external: Vec::new(),
            truncated: false,
        }
    }
}

impl<V: DepVersion> DepPlan<V> {
    /// Dependencies that will be downloaded with the picked project.
    pub fn dependencies(&self) -> &[V] {
        self.versions.get(1..).unwrap_or(&[])
    }

    /// Display name of a project id from the plan.
    pub fn title(&self, project_id: &str) -> String {
        self.titles.get(project_id).cloned().unwrap_or_else(|| project_id.to_owned())
    }

    /// Titles of the dependencies that will be downloaded, in install order.
    pub fn dependency_titles(&self) -> Vec<String> {
        self.dependencies().iter().map(|v| self.title(v.project_id())).collect()
    }

    /// Every project id the plan mentions (for the title lookup).
    pub fn ids_to_name(&self) -> Vec<String> {
        let mut ids: Vec<String> = self
            .versions
            .iter()
            .map(|v| v.project_id().to_owned())
            .chain(self.unavailable.iter().cloned())
            .chain(self.incompatible.iter().cloned())
            .chain(self.optional.iter().cloned())
            .collect();
        ids.sort();
        ids.dedup();
        ids
    }
}

/// Why a walk failed.
#[derive(Debug)]
pub enum ResolveError<E> {
    /// The picked project has no usable version (its id).
    NoCompatibleVersion(String),
    Source(E),
}

/// Walks `roots` and their dependencies. See the module docs for the rules.
pub async fn resolve<S, I>(
    source: &S,
    roots: &[DepRef],
    spec: WalkSpec,
    installed: &I,
) -> Result<DepPlan<S::Version>, ResolveError<S::Error>>
where
    S: DepSource,
    I: InstalledSet<S::Version> + Sync,
{
    let mut plan: DepPlan<S::Version> = DepPlan::default();
    let mut seen: HashSet<String> = HashSet::new();
    let mut optional: Vec<String> = Vec::new();
    let mut external: Vec<ExternalDep> = Vec::new();
    // (reference, is the picked target)
    let mut queue: VecDeque<(DepRef, bool)> =
        roots.iter().enumerate().map(|(i, r)| (r.clone(), i == 0 && spec.first_is_target)).collect();
    while let Some((dep, root)) = queue.pop_front() {
        if plan.versions.len() >= MAX_DEPENDENCIES {
            plan.truncated = true;
            break;
        }
        if !root && let Some(p) = &dep.project {
            if seen.contains(p) {
                continue;
            }
            if installed.has_project(p) {
                seen.insert(p.clone());
                plan.already_installed.push(p.clone());
                continue;
            }
        }
        let fetched = match source.fetch(&dep).await {
            Ok(v) => v,
            Err(e) if !root && S::is_not_found(&e) => None,
            Err(e) => return Err(ResolveError::Source(e)),
        };
        let Some(version) = fetched else {
            let id = dep.project.clone().or(dep.version.clone()).unwrap_or_default();
            if root {
                return Err(ResolveError::NoCompatibleVersion(id));
            }
            if let Some(p) = &dep.project {
                seen.insert(p.clone());
            }
            if !plan.unavailable.contains(&id) {
                plan.unavailable.push(id);
            }
            continue;
        };
        // A pinned version (or a name-based reference) can lead to a project met another way.
        if !seen.insert(version.project_id().to_owned()) && !root {
            continue;
        }
        if !root && installed.has_version(&version) {
            plan.already_installed.push(version.project_id().to_owned());
            continue;
        }
        for (kind, d) in version.dependency_refs() {
            match kind {
                DepKind::Required if spec.walk_dependencies && (d.project.is_some() || d.version.is_some()) => {
                    queue.push_back((d, false));
                }
                DepKind::Optional => optional.extend(d.project),
                DepKind::Incompatible => {
                    if let Some(p) = &d.project
                        && installed.conflicts(&version, p)
                        && !plan.incompatible.contains(p)
                    {
                        plan.incompatible.push(p.clone());
                    }
                }
                _ => {}
            }
        }
        external.extend(version.external_dependencies());
        plan.versions.push(version);
    }
    for p in optional {
        if !seen.contains(&p) && !installed.has_project(&p) && !plan.optional.contains(&p) {
            plan.optional.push(p);
        }
    }
    for e in external {
        if !installed.has_name(&e.name) && !plan.external.iter().any(|x| x.name.eq_ignore_ascii_case(&e.name)) {
            plan.external.push(e);
        }
    }
    let ids = plan.ids_to_name();
    plan.titles = source.titles(&ids).await;
    Ok(plan)
}

#[cfg(test)]
mod tests {
    use std::pin::pin;
    use std::task::{Context, Poll, Waker};

    use super::*;

    fn block_on<F: Future>(f: F) -> F::Output {
        let mut f = pin!(f);
        let mut cx = Context::from_waker(Waker::noop());
        loop {
            if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
                return v;
            }
        }
    }

    #[derive(Debug, Clone)]
    struct V {
        project: String,
        deps: Vec<(DepKind, DepRef)>,
        ext: Vec<ExternalDep>,
    }

    impl DepVersion for V {
        fn project_id(&self) -> &str {
            &self.project
        }
        fn dependency_refs(&self) -> Vec<(DepKind, DepRef)> {
            self.deps.clone()
        }
        fn external_dependencies(&self) -> Vec<ExternalDep> {
            self.ext.clone()
        }
    }

    struct Src(HashMap<String, V>);

    impl DepSource for Src {
        type Version = V;
        type Error = String;
        async fn fetch(&self, dep: &DepRef) -> Result<Option<V>, String> {
            match dep.project.as_deref() {
                Some("boom") => Err("boom".into()),
                Some("gone") => Err("404".into()),
                Some(p) => Ok(self.0.get(p).cloned()),
                None => Ok(None),
            }
        }
        fn is_not_found(e: &String) -> bool {
            e == "404"
        }
        async fn titles(&self, ids: &[String]) -> HashMap<String, String> {
            ids.iter().map(|i| (i.clone(), i.to_uppercase())).collect()
        }
    }

    #[derive(Default)]
    struct Inst(HashSet<String>);

    impl InstalledSet<V> for Inst {
        fn has_project(&self, p: &str) -> bool {
            self.0.contains(p)
        }
        fn has_version(&self, v: &V) -> bool {
            self.0.contains(&v.project)
        }
        fn has_name(&self, n: &str) -> bool {
            self.0.contains(n)
        }
    }

    fn v(p: &str, deps: &[(DepKind, &str)]) -> (String, V) {
        (
            p.to_owned(),
            V {
                project: p.into(),
                deps: deps.iter().map(|(k, d)| (*k, DepRef::project(*d))).collect(),
                ext: Vec::new(),
            },
        )
    }

    #[test]
    fn walks_dedups_and_reports() {
        use DepKind::*;
        let mut map: HashMap<String, V> = [
            v("a", &[(Required, "b"), (Required, "c"), (Optional, "o"), (Incompatible, "x")]),
            v("b", &[(Required, "c"), (Required, "a"), (Required, "missing"), (Required, "gone")]),
            v("c", &[(Required, "i"), (Embedded, "e")]),
            v("o", &[]),
        ]
        .into_iter()
        .collect();
        map.get_mut("c").unwrap().ext = vec![
            ExternalDep { name: "ProtocolLib".into(), url: "https://x".into(), required: true },
            ExternalDep { name: "here".into(), url: "https://y".into(), required: true },
        ];
        let inst = Inst(["i", "x", "here"].into_iter().map(String::from).collect());
        let plan = block_on(resolve(&Src(map), &[DepRef::project("a")], WalkSpec::default(), &inst)).unwrap();
        let ids: Vec<&str> = plan.versions.iter().map(|v| v.project.as_str()).collect();
        assert_eq!(ids, vec!["a", "b", "c"]);
        assert_eq!(plan.dependency_titles(), vec!["B", "C"]);
        assert_eq!(plan.unavailable, vec!["missing", "gone"]);
        assert_eq!(plan.already_installed, vec!["i"]);
        assert_eq!(plan.incompatible, vec!["x"]);
        assert_eq!(plan.optional, vec!["o"]);
        assert_eq!(plan.external.len(), 1);
        assert_eq!(plan.external[0].name, "ProtocolLib");
        assert!(!plan.truncated);
    }

    #[test]
    fn target_and_requested_roots() {
        let map: HashMap<String, V> = [v("a", &[]), v("o", &[])].into_iter().collect();
        let src = Src(map);
        let inst = Inst(["a".to_owned()].into_iter().collect());
        // The picked target is reinstalled even when present.
        let plan = block_on(resolve(&src, &[DepRef::project("a")], WalkSpec::default(), &inst)).unwrap();
        assert_eq!(plan.versions.len(), 1);
        // A missing target fails; other errors propagate.
        assert!(matches!(
            block_on(resolve(&src, &[DepRef::project("nope")], WalkSpec::default(), &inst)),
            Err(ResolveError::NoCompatibleVersion(p)) if p == "nope"
        ));
        assert!(matches!(
            block_on(resolve(&src, &[DepRef::project("boom")], WalkSpec::default(), &inst)),
            Err(ResolveError::Source(_))
        ));
        // Requested roots (missing dependencies): installed ones skipped, unknown ones reported.
        let spec = WalkSpec { walk_dependencies: true, first_is_target: false };
        let roots = [DepRef::project("a"), DepRef::project("o"), DepRef::project("nope")];
        let plan = block_on(resolve(&src, &roots, spec, &inst)).unwrap();
        assert_eq!(plan.versions.iter().map(|v| v.project.as_str()).collect::<Vec<_>>(), vec!["o"]);
        assert_eq!(plan.already_installed, vec!["a"]);
        assert_eq!(plan.unavailable, vec!["nope"]);
    }

    #[test]
    fn cap_stops_runaway_graphs() {
        let map: HashMap<String, V> = (0..200)
            .map(|i| {
                let next = format!("p{}", i + 1);
                let (k, mut val) = v(&format!("p{i}"), &[]);
                val.deps = vec![(DepKind::Required, DepRef::project(next))];
                (k, val)
            })
            .collect();
        let plan =
            block_on(resolve(&Src(map), &[DepRef::project("p0")], WalkSpec::default(), &Inst::default())).unwrap();
        assert_eq!(plan.versions.len(), MAX_DEPENDENCIES);
        assert!(plan.truncated);
    }
}
