//! Layer 5: `MibResolver` orchestrating BFS import closure, bounded parallel
//! parsing, SHA-256/TTL caching, offline fallback, alias reconciliation, and
//! non-aborting dependency/OID resolution.

pub mod cache;
pub mod dependency;
pub mod oid_resolver;

use std::collections::{BTreeMap, BTreeSet};

pub use cache::{CacheEntry, MibCache};
pub use dependency::{
    build_dependency_graph, find_cycles, topological_sort, topological_sort_with_cycles,
};
pub use oid_resolver::{format_oid, resolve_oids};

use crate::config::{CompilerConfig, validate_mib_name};
use crate::constants::BASE_MIBS;
use crate::error::TrishulError;
use crate::model::{ClosureContext, CompileMode, MibModule, TopoResult};
use crate::parser::smi_parser::parse_mib_with_options;
use crate::reader::{MibReader, sha256_hex};

/// Complete result produced by [`MibResolver::resolve`].
#[derive(Clone, Debug, Default)]
pub struct ResolveResult {
    /// Resolved closure of loaded modules and alias mappings.
    pub context: ClosureContext,
    /// Deterministic topological ordering and any detected dependency cycles.
    pub topo: TopoResult,
    /// Non-base MIB module names that could not be found in any reader or cache.
    pub missing: Vec<String>,
    /// Per-module non-missing errors (parse, network, size limit, I/O).
    pub errors: BTreeMap<String, TrishulError>,
    /// Module names served from disk cache (fingerprint hit or offline fallback).
    pub cached_modules: BTreeSet<String>,
    /// Origin descriptor for each loaded module (`file`, `zip`, `http`, or `cache:...`).
    pub source_paths: BTreeMap<String, String>,
}

enum WaveOutcome {
    Loaded {
        requested: String,
        module: Box<MibModule>,
        origin: String,
        fingerprint: String,
        from_cache: bool,
    },
    NotFound {
        requested: String,
    },
    Error {
        requested: String,
        err: TrishulError,
    },
}

/// Orchestrates MIB import-closure discovery, caching, parsing, and OID resolution.
pub struct MibResolver<'a> {
    reader: &'a dyn MibReader,
    cache: Option<MibCache>,
    compile_mode: CompileMode,
    include_texts: bool,
    jobs: Option<usize>,
}

impl<'a> MibResolver<'a> {
    /// Creates a new [`MibResolver`] from a [`MibReader`] and [`CompilerConfig`].
    #[must_use]
    pub fn new(reader: &'a dyn MibReader, config: &CompilerConfig) -> Self {
        let cache = config
            .cache_dir
            .as_ref()
            .map(|dir| MibCache::new(dir, config.cache_ttl_days));
        let compile_mode = if config.permissive {
            CompileMode::Permissive
        } else {
            CompileMode::Strict
        };
        Self {
            reader,
            cache,
            compile_mode,
            include_texts: !config.no_texts,
            jobs: config.jobs,
        }
    }

    /// Overrides the disk cache instance (`None` disables caching).
    #[must_use]
    pub fn with_cache(mut self, cache: Option<MibCache>) -> Self {
        self.cache = cache;
        self
    }

    /// Overrides the parser compilation mode (`Strict` or `Permissive`).
    #[must_use]
    pub const fn with_compile_mode(mut self, mode: CompileMode) -> Self {
        self.compile_mode = mode;
        self
    }

    /// Overrides whether description/metadata texts are retained in cache keys.
    #[must_use]
    pub const fn with_include_texts(mut self, include_texts: bool) -> Self {
        self.include_texts = include_texts;
        self
    }

    /// Overrides the parallel worker thread count (`Some(1)` forces sequential parsing).
    #[must_use]
    pub const fn with_jobs(mut self, jobs: Option<usize>) -> Self {
        self.jobs = jobs;
        self
    }

    /// Resolves the full transitive import closure starting from `roots`.
    ///
    /// Performs BFS discovery, optional bounded `rayon` parallel parsing,
    /// SHA-256/TTL cache lookups, offline cache fallback on [`TrishulError::MibNotFound`]
    /// (never on [`TrishulError::Network`]), misnamed-file alias reconciliation,
    /// non-aborting Tarjan SCC cycle handling, and O(N) OID resolution.
    ///
    /// # Errors
    ///
    /// Returns [`TrishulError::InvalidMibName`] if any root module name fails validation.
    #[allow(clippy::too_many_lines)]
    pub fn resolve(&self, roots: &[&str]) -> Result<ResolveResult, TrishulError> {
        let mut visited = BTreeSet::new();
        let mut frontier = Vec::new();
        for &root in roots {
            validate_mib_name(root)?;
            if visited.insert(root.to_owned()) {
                frontier.push(root.to_owned());
            }
        }
        frontier.sort();

        let mut modules: BTreeMap<String, MibModule> = BTreeMap::new();
        let mut aliases: BTreeMap<String, String> = BTreeMap::new();
        let mut missing: BTreeSet<String> = BTreeSet::new();
        let mut errors: BTreeMap<String, TrishulError> = BTreeMap::new();
        let mut cached_modules: BTreeSet<String> = BTreeSet::new();
        let mut source_paths: BTreeMap<String, String> = BTreeMap::new();

        #[cfg(feature = "parallel")]
        let thread_pool = match self.jobs {
            Some(n) if n > 1 => rayon::ThreadPoolBuilder::new().num_threads(n).build().ok(),
            _ => None,
        };

        while !frontier.is_empty() {
            #[cfg(feature = "parallel")]
            let mut outcomes = self.process_wave(&frontier, thread_pool.as_ref());
            #[cfg(not(feature = "parallel"))]
            let mut outcomes = self.process_wave(&frontier);
            outcomes.sort_by(|a, b| a.requested_name().cmp(b.requested_name()));

            let mut next_frontier_set = BTreeSet::new();

            for outcome in outcomes {
                match outcome {
                    WaveOutcome::Loaded {
                        requested,
                        module,
                        origin,
                        fingerprint,
                        from_cache,
                    } => {
                        let declared = module.name.clone();
                        if requested != declared {
                            aliases.insert(requested.clone(), declared.clone());
                            visited.insert(declared.clone());
                        }

                        if from_cache {
                            cached_modules.insert(declared.clone());
                        } else {
                            cached_modules.remove(&declared);
                            if let Some(cache) = &self.cache {
                                let _ = cache.put(
                                    &declared,
                                    &module,
                                    &fingerprint,
                                    self.compile_mode,
                                    self.include_texts,
                                );
                            }
                        }

                        source_paths.insert(declared.clone(), origin);

                        for imp_mod in module.imports.keys() {
                            if validate_mib_name(imp_mod).is_err() {
                                continue;
                            }
                            let resolved_imp = aliases
                                .get(imp_mod)
                                .map_or(imp_mod.as_str(), String::as_str);
                            if !visited.contains(imp_mod)
                                && !visited.contains(resolved_imp)
                                && !modules.contains_key(resolved_imp)
                            {
                                visited.insert(imp_mod.clone());
                                next_frontier_set.insert(imp_mod.clone());
                            }
                        }

                        modules.insert(declared, *module);
                    }
                    WaveOutcome::NotFound { requested } => {
                        if !BASE_MIBS.contains(&requested.as_str()) {
                            missing.insert(requested);
                        }
                    }
                    WaveOutcome::Error { requested, err } => {
                        errors.insert(requested, err);
                    }
                }
            }

            frontier = next_frontier_set.into_iter().collect();
        }

        let mut context = ClosureContext { modules, aliases };

        let graph = build_dependency_graph(&context.modules, &context.aliases);
        let topo = topological_sort_with_cycles(&graph);

        for cycle in &topo.cycles {
            let msg = format!("circular dependency detected: {}", cycle.join(" -> "));
            for mod_name in cycle {
                if let Some(module) = context.modules.get_mut(mod_name) {
                    module.warnings.push(msg.clone());
                }
            }
        }

        resolve_oids(&mut context);

        Ok(ResolveResult {
            context,
            topo,
            missing: missing.into_iter().collect(),
            errors,
            cached_modules,
            source_paths,
        })
    }

    #[cfg(feature = "parallel")]
    fn process_wave(
        &self,
        frontier: &[String],
        pool: Option<&rayon::ThreadPool>,
    ) -> Vec<WaveOutcome> {
        use rayon::prelude::*;
        match self.jobs {
            Some(1) => frontier.iter().map(|n| self.fetch_and_parse(n)).collect(),
            Some(n) if n > 1 => {
                if let Some(pool) = pool {
                    return pool.install(|| {
                        frontier
                            .par_iter()
                            .map(|n| self.fetch_and_parse(n))
                            .collect()
                    });
                }
                frontier.iter().map(|n| self.fetch_and_parse(n)).collect()
            }
            _ => frontier
                .par_iter()
                .map(|n| self.fetch_and_parse(n))
                .collect(),
        }
    }

    #[cfg(not(feature = "parallel"))]
    fn process_wave(&self, frontier: &[String]) -> Vec<WaveOutcome> {
        frontier.iter().map(|n| self.fetch_and_parse(n)).collect()
    }

    #[allow(clippy::too_many_lines)]
    fn fetch_and_parse(&self, requested: &str) -> WaveOutcome {
        match self.reader.fetch(requested) {
            Ok(fetched) => {
                let fingerprint = if fetched.fingerprint.is_empty() {
                    sha256_hex(fetched.content.as_bytes())
                } else {
                    fetched.fingerprint
                };

                if let Some(cache) = &self.cache {
                    let cached = cache
                        .get(
                            requested,
                            &fingerprint,
                            self.compile_mode,
                            self.include_texts,
                        )
                        .ok()
                        .flatten()
                        .or_else(|| {
                            fetched
                                .declared_name
                                .as_deref()
                                .filter(|decl| *decl != requested)
                                .and_then(|decl| {
                                    cache
                                        .get(
                                            decl,
                                            &fingerprint,
                                            self.compile_mode,
                                            self.include_texts,
                                        )
                                        .ok()
                                        .flatten()
                                })
                        });

                    if let Some(mut module) = cached {
                        if module.name != requested {
                            module
                                .aliases
                                .insert(requested.to_owned(), module.name.clone());
                        }
                        return WaveOutcome::Loaded {
                            requested: requested.to_owned(),
                            module: Box::new(module),
                            origin: fetched.origin,
                            fingerprint,
                            from_cache: true,
                        };
                    }
                }

                match parse_mib_with_options(
                    &fetched.content,
                    self.compile_mode,
                    !self.include_texts,
                ) {
                    Ok(mut module) => {
                        if module.name != requested {
                            module
                                .aliases
                                .insert(requested.to_owned(), module.name.clone());
                        }
                        WaveOutcome::Loaded {
                            requested: requested.to_owned(),
                            module: Box::new(module),
                            origin: fetched.origin,
                            fingerprint,
                            from_cache: false,
                        }
                    }
                    Err(err) => WaveOutcome::Error {
                        requested: requested.to_owned(),
                        err,
                    },
                }
            }
            Err(TrishulError::MibNotFound { .. }) => {
                if let Some(cache) = &self.cache
                    && let Ok(Some(mut module)) =
                        cache.get_offline_fallback(requested, self.compile_mode, self.include_texts)
                {
                    if module.name != requested {
                        module
                            .aliases
                            .insert(requested.to_owned(), module.name.clone());
                    }
                    return WaveOutcome::Loaded {
                        requested: requested.to_owned(),
                        module: Box::new(module),
                        origin: format!("cache:{requested}"),
                        fingerprint: String::new(),
                        from_cache: true,
                    };
                }
                WaveOutcome::NotFound {
                    requested: requested.to_owned(),
                }
            }
            // NEVER fall back to stale cache on Network, SizeLimit, or other fatal errors.
            Err(err) => WaveOutcome::Error {
                requested: requested.to_owned(),
                err,
            },
        }
    }
}

impl WaveOutcome {
    fn requested_name(&self) -> &str {
        match self {
            Self::Loaded { requested, .. }
            | Self::NotFound { requested }
            | Self::Error { requested, .. } => requested,
        }
    }
}
