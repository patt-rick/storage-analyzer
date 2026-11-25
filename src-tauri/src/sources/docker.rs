//! Docker's reclaimable data (spec: Docker): dangling images, the build
//! cache, unused tagged images and stopped containers. Read from, and
//! removed by, the `docker` CLI, only on a local engine (Docker Desktop's
//! named pipe). Volumes are never touched.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::Duration;

use serde::Deserialize;

use super::{ScanCtx, Source};
use crate::defaults;
use crate::git::GitBadge;
use crate::model::{Candidate, CandidateKind, CleanOutcome, DockerItem, DockerRef};
use crate::proc::{exit_text, last_line, Output, ProcError, SystemTools, Tools, TOOL_TIMEOUT};
use crate::size::Measured;

pub const GROUP: &str = "Docker";
/// Detection commands (spec: 60 s).
pub const DETECT_TIMEOUT: Duration = Duration::from_secs(60);
/// Inherited variables that could point docker, or its build commands,
/// elsewhere (`DOCKER_HOST`, `DOCKER_CONTEXT`, `DOCKER_CONFIG`,
/// `BUILDX_BUILDER`, …): removed for every run.
const DOCKER_VARS: &[&str] = &["DOCKER_", "BUILDX_"];
const ENV: &[(&str, &str)] = &[("NoDefaultCurrentDirectoryInExePath", "1")];

pub const ENGINE_ID: &str = "docker:engine";
pub const DANGLING_ID: &str = "docker:dangling-images";
pub const UNUSED_ID: &str = "docker:unused-images";
pub const BUILD_CACHE_ID: &str = "docker:build-cache";
pub const CONTAINER_PREFIX: &str = "docker:container:";

const NONE: &str = "<none>";
/// Container states that mean "stopped" (not running, paused or restarting).
const STOPPED: &[&str] = &["exited", "created", "dead"];
pub const UNREADABLE: &str = "Docker reported something Sweep can't read";
const BAD_CONTEXT: &str = "Docker's context can't be read";
const NOT_RUNNING: &str = "Docker not running";
/// A named pipe on this machine (`.`); `npipe:////host/...` is another one.
const LOCAL_PIPE: &str = "npipe:////./pipe/";

// ---------------------------------------------------------------- parsing

/// An image Sweep may offer: its id, its tags (none when dangling), and
/// what removing it frees (`UniqueSize`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    pub id: String,
    pub labels: Vec<String>,
    pub bytes: u64,
}

/// One row Sweep may offer, by Docker's own figures.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row {
    Container { id: String, name: String, image: String, bytes: u64 },
    Dangling(Vec<Image>),
    Unused(Vec<Image>),
    BuildCache { bytes: u64 },
}

/// Docker's sizes ("333.3kB", "1.31GB", "0B"): decimal units, as go-units
/// `HumanSize` writes them. `None` for anything else.
pub fn parse_size(s: &str) -> Option<u64> {
    let unit_at = s.find(|c: char| !(c.is_ascii_digit() || c == '.'))?;
    let (num, unit) = s.split_at(unit_at);
    if num.is_empty() {
        return None;
    }
    let n: f64 = num.parse().ok()?;
    let mult = match unit {
        "B" => 1e0,
        "kB" => 1e3,
        "MB" => 1e6,
        "GB" => 1e9,
        "TB" => 1e12,
        "PB" => 1e15,
        _ => return None,
    };
    let v = (n * mult).round();
    (v.is_finite() && v >= 0.0 && v < u64::MAX as f64).then_some(v as u64)
}

fn is_hex64(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// An image id: `sha256:` + 64 hex. Never a flag.
fn valid_image_id(s: &str) -> bool {
    s.strip_prefix("sha256:").is_some_and(is_hex64)
}

/// Docker's own rule for context names (2+ characters): never a flag,
/// never a path.
fn valid_context(s: &str) -> bool {
    s.len() >= 2
        && s.bytes().next().is_some_and(|b| b.is_ascii_alphanumeric())
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.+-".contains(&b))
}

/// `npipe:////./pipe/<name>` with a plain pipe name: this machine only
/// (`..` could climb out of `\\.\pipe\` to another host).
fn is_local_pipe(host: &str) -> bool {
    host.strip_prefix(LOCAL_PIPE).is_some_and(|name| {
        !name.is_empty()
            && !name.contains("..")
            && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
    })
}

#[derive(Deserialize)]
struct ContextInfo {
    #[serde(rename = "Name")]
    name: String,
    #[serde(rename = "Endpoints")]
    endpoints: Endpoints,
}

#[derive(Deserialize)]
struct Endpoints {
    docker: Endpoint,
}

#[derive(Deserialize)]
struct Endpoint {
    #[serde(rename = "Host")]
    host: String,
}

/// From `docker context inspect`: the current context's name and endpoint,
/// if the engine is on this machine.
pub fn local_context(json: &[u8]) -> Result<(String, String), String> {
    let v: Vec<ContextInfo> = serde_json::from_slice(json).map_err(|_| BAD_CONTEXT.to_string())?;
    let [c] = v.as_slice() else { return Err(BAD_CONTEXT.into()) };
    if !valid_context(&c.name) {
        return Err(BAD_CONTEXT.into());
    }
    if !is_local_pipe(&c.endpoints.docker.host) {
        return Err("Remote Docker context, skipped".into());
    }
    Ok((c.name.clone(), c.endpoints.docker.host.clone()))
}

// No `#[serde(default)]`: a missing key is `None` anyway, and a JSON array
// (which serde would take field by field) must not read as "nothing".
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Df {
    images: Option<Vec<DfImage>>,
    containers: Option<Vec<DfContainer>>,
    build_cache: Option<Vec<DfBuild>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct DfImage {
    #[serde(rename = "ID")]
    id: String,
    repository: String,
    tag: String,
    containers: String,
    unique_size: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct DfContainer {
    #[serde(rename = "ID")]
    id: String,
    names: String,
    image: String,
    state: String,
    size: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct DfBuild {
    in_use: String,
    shared: String,
    size: String,
}

/// From `docker system df -v --format json`: what Sweep may offer. Only the
/// entries it would offer must be readable; any of those that isn't refuses
/// the whole source (nothing half-read is offered).
pub fn rows(json: &[u8]) -> Result<Vec<Row>, String> {
    let bad = || UNREADABLE.to_string();
    let df: Df = serde_json::from_slice(json).map_err(|_| bad())?;
    let mut out = Vec::new();

    for c in df.containers.unwrap_or_default() {
        if !STOPPED.contains(&c.state.as_str()) {
            continue;
        }
        if !is_hex64(&c.id) {
            return Err(bad());
        }
        let bytes = parse_size(&c.size).ok_or_else(bad)?;
        out.push(Row::Container { id: c.id, name: c.names, image: c.image, bytes });
    }

    // `df -v` lists an image once per tag, with the same id: one entry each.
    struct Seen {
        labels: Vec<String>,
        unique_size: String,
        used: bool,
        dangling: bool,
    }
    let mut images: BTreeMap<String, Seen> = BTreeMap::new();
    for i in df.images.unwrap_or_default() {
        if !valid_image_id(&i.id) {
            return Err(bad());
        }
        // A count Sweep can't read is in use: never offered.
        let used = i.containers.parse::<u64>().map_or(true, |n| n > 0);
        let dangling = i.repository == NONE && i.tag == NONE;
        let e = images.entry(i.id).or_insert(Seen { labels: vec![], unique_size: i.unique_size, used, dangling });
        e.used |= used;
        e.dangling &= dangling;
        if !dangling {
            e.labels.push(if i.tag == NONE { i.repository } else { format!("{}:{}", i.repository, i.tag) });
        }
    }
    let (mut dangling, mut unused) = (Vec::new(), Vec::new());
    for (id, s) in images.into_iter().filter(|(_, s)| !s.used) {
        let bytes = parse_size(&s.unique_size).ok_or_else(bad)?;
        if s.dangling {
            dangling.push(Image { id, labels: vec![], bytes });
        } else {
            unused.push(Image { id, labels: s.labels, bytes });
        }
    }
    if !dangling.is_empty() {
        out.push(Row::Dangling(dangling));
    }
    if !unused.is_empty() {
        out.push(Row::Unused(unused));
    }

    let mut cache = 0u64;
    for b in df.build_cache.unwrap_or_default() {
        // Shared entries belong to images; in-use ones a running build holds.
        if b.in_use == "false" && b.shared == "false" {
            cache = cache.saturating_add(parse_size(&b.size).ok_or_else(bad)?);
        }
    }
    if cache > 0 {
        out.push(Row::BuildCache { bytes: cache });
    }
    Ok(out)
}

#[derive(Deserialize)]
struct DfLine {
    #[serde(rename = "Size")]
    size: String,
}

/// From `docker system df --format json`: Docker's whole total (every
/// line's `Size`). `None` if any line can't be read.
pub fn total(jsonl: &[u8]) -> Option<u64> {
    let text = std::str::from_utf8(jsonl).ok()?;
    let mut sum = 0u64;
    let mut any = false;
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let l: DfLine = serde_json::from_str(line).ok()?;
        sum = sum.saturating_add(parse_size(&l.size)?);
        any = true;
    }
    any.then_some(sum)
}

/// Does a failed `docker` say it couldn't reach the engine?
fn cant_connect(stderr: &[u8]) -> bool {
    let s = String::from_utf8_lossy(stderr).to_ascii_lowercase();
    ["failed to connect", "error during connect", "is the docker daemon running", "cannot find the file specified"]
        .iter()
        .any(|m| s.contains(m))
}

// ----------------------------------------------------------------- source

/// `docker` and the local context every command is pinned to (Decision 1).
struct Engine {
    docker: PathBuf,
    cwd: PathBuf,
    context: String,
    endpoint: String,
}

/// Docker's dangling images, build cache, unused tagged images and stopped
/// containers on the local engine.
pub struct DockerSource {
    tools: Box<dyn Tools>,
    /// Where docker runs: the Windows folder (admin-owned, no project or
    /// config files Sweep doesn't control).
    cwd: Option<PathBuf>,
}

impl DockerSource {
    pub fn new(tools: Box<dyn Tools>, cwd: Option<PathBuf>) -> Self {
        DockerSource { tools, cwd }
    }

    pub fn standard() -> Self {
        DockerSource::new(Box::new(SystemTools), crate::platform::windows_dir())
    }

    /// `Ok(None)`: docker isn't installed. `Err`: why Docker can't be used.
    fn engine(&self) -> Result<Option<Engine>, String> {
        let Some(docker) = self.tools.find("docker") else { return Ok(None) };
        let cwd = self.cwd.clone().ok_or("Can't find a safe folder to run docker in")?;
        let args = ["context".to_string(), "inspect".to_string()];
        let out = match self.tools.run_for(&docker, &args, &cwd, ENV, DOCKER_VARS, DETECT_TIMEOUT) {
            Ok(o) if o.code == Some(0) => o,
            _ => return Err(BAD_CONTEXT.into()),
        };
        let (context, endpoint) = local_context(&out.stdout)?;
        Ok(Some(Engine { docker, cwd, context, endpoint }))
    }

    /// `docker --context=<pinned> <args>`.
    fn docker(&self, e: &Engine, args: &[&str], env: &[(&str, &str)], timeout: Duration) -> Result<Output, ProcError> {
        let mut a = vec![format!("--context={}", e.context)];
        a.extend(args.iter().map(|s| s.to_string()));
        self.tools.run_for(&e.docker, &a, &e.cwd, env, DOCKER_VARS, timeout)
    }

    fn read_rows(&self, e: &Engine) -> Result<Vec<Row>, String> {
        match self.docker(e, &["system", "df", "-v", "--format", "json"], ENV, DETECT_TIMEOUT) {
            Ok(o) if o.code == Some(0) => rows(&o.stdout),
            Ok(o) if cant_connect(&o.stderr) => Err(NOT_RUNNING.into()),
            Ok(o) => Err(format!("Docker can't be read: {}", last_line(&o.stderr))),
            Err(ProcError::TimedOut) => Err("Docker didn't answer within 60 s".into()),
            Err(err) => Err(format!("docker {err}")),
        }
    }

    /// Docker's whole total now (`system df`), for "freed" (Decision 9).
    fn total_now(&self, e: &Engine) -> Option<u64> {
        match self.docker(e, &["system", "df", "--format", "json"], ENV, DETECT_TIMEOUT) {
            Ok(o) if o.code == Some(0) => total(&o.stdout),
            _ => None,
        }
    }
}

/// The one grey row when Docker can't be used (Decision 4).
fn refused(reason: String) -> Candidate {
    Candidate {
        id: ENGINE_ID.into(),
        kind: CandidateKind::Docker,
        path: "Docker".into(),
        folder: "Docker".into(),
        project: GROUP.into(),
        size: Some(0),
        badge: GitBadge::NotApplicable,
        last_touched: None,
        eligible: false,
        reason: Some(reason),
        note: None,
        pre_ticked: false,
        tick_reason: None,
        canonical: String::new(),
        docker: None,
    }
}

/// "a, b, c and 2 more".
fn short_list(labels: &[String]) -> String {
    match labels.len() {
        0..=3 => labels.join(", "),
        n => format!("{} and {} more", labels[..3].join(", "), n - 3),
    }
}

/// What the dialog calls a dangling image: its short id.
fn short_id(id: &str) -> String {
    id.trim_start_matches("sha256:").chars().take(12).collect()
}

fn candidate(e: &Engine, row: Row, ctx: &ScanCtx) -> Candidate {
    let sum = |imgs: &[Image]| imgs.iter().fold(0u64, |s, i| s.saturating_add(i.bytes));
    let (id, folder, note, items, bytes) = match row {
        Row::Container { id, name, image, bytes } => (
            format!("{CONTAINER_PREFIX}{id}"),
            name.clone(),
            format!("Stopped container · image {image}"),
            vec![DockerItem { id, labels: vec![name] }],
            bytes,
        ),
        Row::Dangling(imgs) => {
            let n = imgs.len();
            let what = if n == 1 { "image" } else { "images" };
            let bytes = sum(&imgs);
            let items = imgs.into_iter().map(|i| DockerItem { labels: vec![short_id(&i.id)], id: i.id }).collect();
            (DANGLING_ID.into(), "Dangling images".into(), format!("{n} untagged {what} · removed with docker rmi"), items, bytes)
        }
        Row::Unused(imgs) => {
            let bytes = sum(&imgs);
            let labels: Vec<String> = imgs.iter().flat_map(|i| i.labels.clone()).collect();
            let items = imgs.into_iter().map(|i| DockerItem { id: i.id, labels: i.labels }).collect();
            (UNUSED_ID.into(), "Unused tagged images".into(), short_list(&labels), items, bytes)
        }
        Row::BuildCache { bytes } => {
            (BUILD_CACHE_ID.into(), "Build cache".into(), "Cleaned with docker builder prune".into(), vec![], bytes)
        }
    };
    let mut c = Candidate {
        id,
        kind: CandidateKind::Docker,
        path: format!("Docker ({}): {folder}", e.context),
        folder,
        project: GROUP.into(),
        size: Some(bytes),
        badge: GitBadge::NotApplicable,
        last_touched: None,
        eligible: true,
        reason: None,
        note: Some(note),
        pre_ticked: false,
        tick_reason: None,
        canonical: String::new(),
        docker: Some(DockerRef { context: e.context.clone(), endpoint: e.endpoint.clone(), items }),
    };
    defaults::apply_tick(&mut c, ctx.now, ctx.age_days);
    c
}

/// Spec: dangling images and build cache start ticked; unused tagged images
/// and stopped containers never do.
pub fn tick_decision(c: &Candidate) -> Result<(), String> {
    let id = c.id.as_str();
    if id.starts_with(CONTAINER_PREFIX) {
        return Err("A stopped container's files may hold data".into());
    }
    match id {
        DANGLING_ID | BUILD_CACHE_ID if c.size.unwrap_or(0) > 0 => Ok(()),
        DANGLING_ID | BUILD_CACHE_ID => Err("Nothing to free".into()),
        UNUSED_ID => Err("Locally built images may not be pulled again".into()),
        _ => Err("Not a Docker item Sweep knows".into()),
    }
}

/// Where a Docker item goes among the one-at-a-time items (Decision 8):
/// containers, then images, then the build cache.
pub fn clean_rank(id: &str) -> u8 {
    if id.starts_with(CONTAINER_PREFIX) {
        return 1;
    }
    match id {
        DANGLING_ID | UNUSED_ID => 2,
        BUILD_CACHE_ID => 3,
        _ => 4,
    }
}

/// Do the tags shown for `id` name more than one repository?
fn in_several_repositories(shown: &DockerRef, id: &str) -> bool {
    let repo = |label: &str| label.rsplit_once(':').filter(|(_, tag)| !tag.contains('/')).map_or(label, |(r, _)| r).to_string();
    shown.items.iter().find(|i| i.id == id).is_some_and(|i| {
        let mut repos: Vec<String> = i.labels.iter().map(|l| repo(l)).collect();
        repos.sort();
        repos.dedup();
        repos.len() > 1
    })
}

fn sorted(v: &[String]) -> Vec<&str> {
    let mut v: Vec<&str> = v.iter().map(String::as_str).collect();
    v.sort_unstable();
    v
}

/// Of what the dialog showed, what is still there now, unchanged, in the
/// same category (Decision 7): the ids to remove and what they free. A
/// tagged image must still carry exactly the tags shown: `docker rmi <id>`
/// removes every tag of one repository.
fn still_there(c: &Candidate, shown: &DockerRef, rows: &[Row]) -> Option<(Vec<String>, u64)> {
    let shown_item = |id: &str| shown.items.iter().find(|i| i.id == id);
    let pick = |imgs: &[Image], same_tags: bool| {
        let keep: Vec<&Image> = imgs
            .iter()
            .filter(|i| shown_item(&i.id).is_some_and(|s| !same_tags || sorted(&s.labels) == sorted(&i.labels)))
            .collect();
        let bytes = keep.iter().fold(0u64, |s, i| s.saturating_add(i.bytes));
        (!keep.is_empty()).then(|| (keep.into_iter().map(|i| i.id.clone()).collect(), bytes))
    };
    rows.iter().find_map(|row| match (c.id.as_str(), row) {
        (DANGLING_ID, Row::Dangling(imgs)) => pick(imgs, false),
        (UNUSED_ID, Row::Unused(imgs)) => pick(imgs, true),
        (BUILD_CACHE_ID, Row::BuildCache { bytes }) => Some((vec![], *bytes)),
        (id, Row::Container { id: now, bytes, .. })
            if id.strip_prefix(CONTAINER_PREFIX) == Some(now.as_str()) && shown_item(now).is_some() =>
        {
            Some((vec![now.clone()], *bytes))
        }
        _ => None,
    })
}

impl DockerSource {
    fn clean_docker(&self, c: &Candidate, dry_run: bool) -> CleanOutcome {
        let skipped = |r: &str| CleanOutcome::Skipped { reason: r.to_string() };
        if !c.eligible {
            return skipped("Not eligible");
        }
        let Some(shown) = &c.docker else { return skipped("Not a Docker item Sweep knows") };
        let e = match self.engine() {
            Ok(Some(e)) => e,
            Ok(None) => return skipped("docker is not installed"),
            Err(reason) => return CleanOutcome::Skipped { reason },
        };
        if e.context != shown.context || e.endpoint != shown.endpoint {
            return skipped("Docker context changed since the scan");
        }
        let rows = match self.read_rows(&e) {
            Ok(rows) => rows,
            Err(reason) => return CleanOutcome::Skipped { reason },
        };
        let Some((ids, bytes)) = still_there(c, shown, &rows) else {
            return skipped("No longer there to remove (in use, running, re-tagged or gone)");
        };
        if dry_run {
            return CleanOutcome::DryRun { bytes, note: None };
        }
        let Some(before) = self.total_now(&e) else {
            return skipped("Docker can't be read right now");
        };
        // One command per id, so each failure is reported (Decision 8). Ids
        // are checked hex (never a flag); `--` ends the options anyway.
        //
        // The build cache: buildx's builder named after the context is always
        // that context's own docker-driver builder (buildx refuses any other
        // builder that name), so the prune reaches the engine whose cache was
        // measured, whatever builder or alias the user selected.
        let builder = format!("--builder={}", e.context);
        let commands: Vec<Vec<&str>> = if c.id == BUILD_CACHE_ID {
            vec![vec!["buildx", "prune", "-f", builder.as_str()]]
        } else if c.id.starts_with(CONTAINER_PREFIX) {
            ids.iter().map(|id| vec!["rm", "--", id.as_str()]).collect()
        } else {
            // `--no-prune`: never the untagged parents the dialog didn't list.
            ids.iter().map(|id| vec!["rmi", "--no-prune", "--", id.as_str()]).collect()
        };
        let mut failures = Vec::new();
        // Tagged in several repositories: `docker rmi <id>` refuses without
        // `--force`, which Sweep never uses. Said plainly, nothing run.
        let several: Vec<&String> = ids.iter().filter(|id| in_several_repositories(shown, id)).collect();
        for id in &several {
            failures.push(format!("{} is tagged in several repositories; remove it in Docker", short_id(id)));
        }
        let commands: Vec<Vec<&str>> =
            commands.into_iter().filter(|cmd| !several.iter().any(|id| cmd.last() == Some(&id.as_str()))).collect();
        let attempted = commands.len() + several.len();
        for cmd in &commands {
            match self.docker(&e, cmd, ENV, TOOL_TIMEOUT) {
                Ok(o) if o.code == Some(0) => {}
                Ok(o) => failures.push(format!("docker {} failed ({}): {}", cmd[0], exit_text(o.code), last_line(&o.stderr))),
                Err(err) => failures.push(format!("docker {} {err}", cmd[0])),
            }
        }
        let freed = self.total_now(&e).map_or(0, |after| before.saturating_sub(after));
        let Some(first) = failures.first() else { return CleanOutcome::Freed { bytes: freed } };
        let reason = match failures.len() {
            1 => first.clone(),
            n => format!("{first}, and {} more", n - 1),
        };
        if failures.len() == attempted && freed == 0 {
            CleanOutcome::Failed { reason }
        } else {
            CleanOutcome::Partial { freed, reason }
        }
    }
}

impl Source for DockerSource {
    fn kind(&self) -> CandidateKind {
        CandidateKind::Docker
    }

    fn detect(&self, ctx: &ScanCtx, found: &(dyn Fn(Candidate) + Sync)) {
        if ctx.cancel.load(Ordering::Relaxed) {
            return;
        }
        let e = match self.engine() {
            Ok(None) => return,
            Ok(Some(e)) => e,
            Err(reason) => return found(refused(reason)),
        };
        if ctx.cancel.load(Ordering::Relaxed) {
            return;
        }
        match self.read_rows(&e) {
            Ok(rows) => rows.into_iter().for_each(|row| found(candidate(&e, row, ctx))),
            Err(reason) => found(refused(reason)),
        }
    }

    /// Never called: Docker rows have no folder to measure (Decision 11).
    fn after_measure(&self, _: &mut Candidate, _: &Measured, _: i64, _: u32) -> Option<&'static str> {
        Some("Not a folder")
    }

    /// Path and name exclusions are about folders; Docker rows have none.
    fn excluded_now(&self, _: &Candidate) -> bool {
        false
    }

    fn clean(&self, c: &Candidate, dry_run: bool) -> CleanOutcome {
        self.clean_docker(c, dry_run)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sources::project::WalkStats;
    use std::path::Path;
    use std::sync::atomic::AtomicBool;
    use std::sync::{Arc, Mutex};

    const CONTEXT: &[u8] = include_bytes!("testdata/docker/context-inspect.json");
    const DF_V: &[u8] = include_bytes!("testdata/docker/df-v.json");
    const DF: &[u8] = include_bytes!("testdata/docker/df.jsonl");

    const IMG: &str = "sha256:a34ab6d7f6f4813f4d0c5469d74685604b962fbdbf5793a7bc7b4998ecb867c8";
    const MYSQL: &str = "21754f358af27f1a4e15ede2a728ce398fac4ffd3800cecf5e1743853e38db15";

    fn hex(n: u8) -> String {
        format!("{n:x}").repeat(64)
    }

    fn img_id(n: u8) -> String {
        format!("sha256:{}", hex(n))
    }

    fn df(images: &str, containers: &str, cache: &str) -> Vec<u8> {
        format!(r#"{{"Images":[{images}],"Containers":[{containers}],"Volumes":null,"BuildCache":[{cache}]}}"#).into_bytes()
    }

    fn image(id: &str, repo: &str, tag: &str, containers: &str, unique: &str) -> String {
        format!(r#"{{"Containers":"{containers}","ID":"{id}","Repository":"{repo}","Tag":"{tag}","Size":"9GB","SharedSize":"0B","UniqueSize":"{unique}"}}"#)
    }

    fn container(id: &str, name: &str, state: &str, size: &str) -> String {
        format!(r#"{{"ID":"{id}","Names":"{name}","Image":"img:1","State":"{state}","Size":"{size}"}}"#)
    }

    // ------------------------------------------------------------ parsers

    #[test]
    fn sizes_read_like_docker_writes_them() {
        assert_eq!(parse_size("0B"), Some(0));
        assert_eq!(parse_size("34B"), Some(34));
        assert_eq!(parse_size("333.3kB"), Some(333_300));
        assert_eq!(parse_size("32.8kB"), Some(32_800));
        assert_eq!(parse_size("1.31GB"), Some(1_310_000_000));
        assert_eq!(parse_size("2.242GB"), Some(2_242_000_000));
        assert_eq!(parse_size("1.5TB"), Some(1_500_000_000_000));
        for bad in ["", "N/A", "12", "1.2 GB", "-1MB", "1.2GiB", "GB", "1e3kB", "1..2MB"] {
            assert_eq!(parse_size(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_recorded_desktop_context_is_local() {
        assert_eq!(
            local_context(CONTEXT).unwrap(),
            ("desktop-linux".to_string(), "npipe:////./pipe/dockerDesktopLinuxEngine".to_string())
        );
    }

    fn ctx_json(name: &str, host: &str) -> String {
        format!(r#"[{{"Name":"{name}","Endpoints":{{"docker":{{"Host":"{host}"}}}}}}]"#)
    }

    #[test]
    fn remote_contexts_are_skipped() {
        for host in [
            "tcp://10.0.0.5:2376",
            "ssh://me@box",
            "npipe:////buildbox/pipe/docker_engine",
            "unix:///var/run/docker.sock",
            "npipe:////./pipe/../UNC/host/pipe/x",
            "npipe:////./pipe/a/b",
            "npipe:////./pipe/",
            "npipe://./pipe/docker_engine",
            "",
        ] {
            assert_eq!(
                local_context(ctx_json("ctx", host).as_bytes()),
                Err("Remote Docker context, skipped".to_string()),
                "{host}"
            );
        }
        assert!(local_context(ctx_json("ctx", "npipe:////./pipe/docker_engine").as_bytes()).is_ok());
    }

    #[test]
    fn odd_context_answers_are_refused() {
        let local = |name: &str| ctx_json(name, "npipe:////./pipe/x");
        assert!(local_context(local("desktop-linux").as_bytes()).is_ok());
        for name in ["-H", "--host=tcp://x", "", "a", "a b", r"..\x", "_x"] {
            assert_eq!(local_context(local(name).as_bytes()), Err(BAD_CONTEXT.to_string()), "{name:?}");
        }
        assert!(local_context(b"[]").is_err(), "no context");
        assert!(local_context(b"not json").is_err());
        let one = local("ab");
        let inner = &one[1..one.len() - 1];
        assert!(local_context(format!("[{inner},{inner}]").as_bytes()).is_err(), "more than one");
    }

    #[test]
    fn the_recorded_engine_gives_its_rows() {
        let rows = rows(DF_V).unwrap();
        let containers: Vec<_> = rows
            .iter()
            .filter_map(|r| match r {
                Row::Container { name, bytes, .. } => Some((name.as_str(), *bytes)),
                _ => None,
            })
            .collect();
        assert_eq!(
            containers,
            [
                ("demo-mysql", 32_800),
                ("demo-firebase-1", 5_120_000),
                ("web-auth-test-1", 36_900),
                ("web-firestore-1", 20_500_000),
                ("web-auth-e2e-1", 36_900),
            ]
        );
        assert!(rows.contains(&Row::Unused(vec![Image {
            id: IMG.into(),
            labels: vec!["node:24-alpine".into()],
            bytes: 333_300,
        }])));
        // Shared entries belong to images: only the rest is reclaimable.
        assert!(rows.contains(&Row::BuildCache { bytes: 53_560 }));
        assert!(!rows.iter().any(|r| matches!(r, Row::Dangling(_))), "none recorded");
        assert_eq!(rows.len(), 7);
    }

    #[test]
    fn dangling_and_unused_images_are_told_apart_and_used_ones_left_out() {
        let json = df(
            &[
                image(&img_id(1), NONE, NONE, "0", "1.5GB"),
                image(&img_id(2), NONE, NONE, "1", "2GB"),
                image(&img_id(3), "app", "v1", "0", "10MB"),
                image(&img_id(3), "app", "latest", "0", "10MB"),
                image(&img_id(4), "digest-only", NONE, "0", "1kB"),
                image(&img_id(5), "busy", "1", "2", "5GB"),
                image(&img_id(6), "odd", "1", "many", "5GB"),
                // In use: its size isn't needed, so an odd one is fine.
                image(&img_id(7), "used", "1", "1", "N/A"),
            ]
            .join(","),
            "",
            "",
        );
        assert_eq!(
            rows(&json).unwrap(),
            [
                Row::Dangling(vec![Image { id: img_id(1), labels: vec![], bytes: 1_500_000_000 }]),
                Row::Unused(vec![
                    Image { id: img_id(3), labels: vec!["app:v1".into(), "app:latest".into()], bytes: 10_000_000 },
                    Image { id: img_id(4), labels: vec!["digest-only".into()], bytes: 1_000 },
                ]),
            ],
            "an image listed per tag counts once; one in use, or with an unreadable count, is never offered"
        );
    }

    #[test]
    fn only_stopped_containers_are_offered() {
        let json = df(
            "",
            &[
                container(&hex(1), "a", "exited", "1kB"),
                container(&hex(2), "b", "running", "?"),
                container(&hex(3), "c", "created", "0B"),
                container(&hex(4), "d", "paused", "1kB"),
                container(&hex(5), "e", "dead", "2kB"),
                container(&hex(6), "f", "restarting", "1kB"),
            ]
            .join(","),
            "",
        );
        let names: Vec<String> = rows(&json)
            .unwrap()
            .into_iter()
            .filter_map(|r| match r {
                Row::Container { name, .. } => Some(name),
                _ => None,
            })
            .collect();
        assert_eq!(names, ["a", "c", "e"]);
    }

    #[test]
    fn no_reclaimable_build_cache_means_no_row() {
        let shared = r#"{"InUse":"false","Shared":"true","Size":"2GB"}"#;
        let used = r#"{"InUse":"true","Shared":"false","Size":"N/A"}"#;
        assert_eq!(rows(&df("", "", &[shared, used].join(","))).unwrap(), []);
        assert_eq!(rows(br#"{"Images":null,"Containers":null,"Volumes":null,"BuildCache":null}"#).unwrap(), []);
    }

    #[test]
    fn anything_unreadable_that_would_be_offered_refuses_the_whole_source() {
        let bad_id = df(&image("sha256:123", "app", "1", "0", "1kB"), "", "");
        let no_prefix = df(&image(&hex(1), "app", "1", "0", "1kB"), "", "");
        let bad_size = df(&image(&img_id(1), "app", "1", "0", "lots"), "", "");
        let bad_container = df("", &container("--all", "x", "exited", "1kB"), "");
        let bad_container_size = df("", &container(&hex(1), "x", "exited", "?"), "");
        let bad_cache = df("", "", r#"{"InUse":"false","Shared":"false","Size":"?"}"#);
        for json in [bad_id, no_prefix, bad_size, bad_container, bad_container_size, bad_cache, b"{".to_vec(), b"[]".to_vec()] {
            assert_eq!(rows(&json), Err(UNREADABLE.to_string()), "{}", String::from_utf8_lossy(&json));
        }
    }

    #[test]
    fn the_recorded_total_sums_every_line() {
        assert_eq!(total(DF), Some(7_581_170_000));
        assert_eq!(total(b""), None);
        assert_eq!(total(b"{\"Size\":\"1GB\"}\n{\"Size\":\"x\"}\n"), None);
        assert_eq!(total(b"{\"Size\":\"1GB\"}\r\n\r\n{\"Size\":\"1kB\"}\r\n"), Some(1_000_001_000));
    }

    // ------------------------------------------------------------- source

    #[derive(Debug, Clone)]
    struct Call {
        args: Vec<String>,
        cwd: PathBuf,
        env: Vec<(String, String)>,
        removed: Vec<String>,
    }

    type Calls = Arc<Mutex<Vec<Call>>>;
    type Answer = dyn Fn(&[String]) -> Result<Output, ProcError> + Send + Sync;

    /// A scripted `docker`: answers by arguments, records every call.
    struct FakeDocker {
        installed: bool,
        answer: Box<Answer>,
        calls: Calls,
    }

    impl Tools for FakeDocker {
        fn find(&self, name: &str) -> Option<PathBuf> {
            (self.installed && name == "docker").then(|| PathBuf::from(r"C:\fake\docker.exe"))
        }
        fn run_for(
            &self,
            _program: &Path,
            args: &[String],
            cwd: &Path,
            env: &[(&str, &str)],
            remove_prefixes: &[&str],
            _timeout: Duration,
        ) -> Result<Output, ProcError> {
            self.calls.lock().unwrap().push(Call {
                args: args.to_vec(),
                cwd: cwd.to_path_buf(),
                env: env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
                removed: remove_prefixes.iter().map(|s| s.to_string()).collect(),
            });
            (self.answer)(args)
        }
    }

    fn ok(stdout: &[u8]) -> Result<Output, ProcError> {
        Ok(Output { code: Some(0), stdout: stdout.to_vec(), stderr: vec![] })
    }

    fn fail(stderr: &str) -> Result<Output, ProcError> {
        Ok(Output { code: Some(1), stdout: vec![], stderr: stderr.as_bytes().to_vec() })
    }

    fn with(installed: bool, cwd: Option<&str>, answer: Box<Answer>) -> (DockerSource, Calls) {
        let calls = Calls::default();
        let tools = FakeDocker { installed, answer, calls: calls.clone() };
        (DockerSource::new(Box::new(tools), cwd.map(PathBuf::from)), calls)
    }

    fn source(answer: impl Fn(&[String]) -> Result<Output, ProcError> + Send + Sync + 'static) -> (DockerSource, Calls) {
        with(true, Some(r"C:\Windows"), Box::new(answer))
    }

    fn argv(args: &[String]) -> Vec<&str> {
        args.iter().map(String::as_str).collect()
    }

    /// The recorded engine: context, `df -v`, and the totals.
    fn recorded(args: &[String]) -> Result<Output, ProcError> {
        match argv(args).as_slice() {
            ["context", "inspect"] => ok(CONTEXT),
            [_, "system", "df", "-v", "--format", "json"] => ok(DF_V),
            [_, "system", "df", "--format", "json"] => ok(DF),
            _ => ok(b""),
        }
    }

    fn detect(src: &DockerSource) -> Vec<Candidate> {
        let stats = WalkStats::default();
        let cancel = AtomicBool::new(false);
        let ctx = ScanCtx { now: 1_800_000_000, age_days: 30, cancel: &cancel, stats: &stats };
        let out = Mutex::new(Vec::new());
        src.detect(&ctx, &|c| out.lock().unwrap().push(c));
        out.into_inner().unwrap()
    }

    #[test]
    fn no_docker_no_rows() {
        let (src, calls) = with(false, Some(r"C:\Windows"), Box::new(recorded));
        assert!(detect(&src).is_empty());
        assert!(calls.lock().unwrap().is_empty());
    }

    #[test]
    fn the_recorded_engine_is_offered_with_the_spec_ticks() {
        let (src, _) = source(recorded);
        let rows = detect(&src);
        assert_eq!(rows.len(), 7);
        for c in &rows {
            assert_eq!(c.kind, CandidateKind::Docker);
            assert_eq!(c.project, GROUP);
            assert!(c.eligible, "{}", c.id);
            assert!(c.size.is_some(), "sized at detect: {}", c.id);
            assert_eq!(c.canonical, "", "no folder");
            let d = c.docker.as_ref().unwrap();
            assert_eq!(
                (d.context.as_str(), d.endpoint.as_str()),
                ("desktop-linux", "npipe:////./pipe/dockerDesktopLinuxEngine")
            );
        }
        let by = |id: &str| rows.iter().find(|c| c.id == id).unwrap_or_else(|| panic!("{id}"));
        let cache = by(BUILD_CACHE_ID);
        assert!(cache.pre_ticked, "build cache starts ticked");
        assert_eq!(cache.size, Some(53_560));
        let unused = by(UNUSED_ID);
        assert!(!unused.pre_ticked);
        assert_eq!(unused.tick_reason.as_deref(), Some("Locally built images may not be pulled again"));
        assert_eq!(unused.docker.as_ref().unwrap().items, [DockerItem { id: IMG.into(), labels: vec!["node:24-alpine".into()] }]);
        let mysql = by(&format!("{CONTAINER_PREFIX}{MYSQL}"));
        assert_eq!(mysql.folder, "demo-mysql");
        assert!(!mysql.pre_ticked);
        assert_eq!(mysql.tick_reason.as_deref(), Some("A stopped container's files may hold data"));
        assert_eq!(mysql.path, "Docker (desktop-linux): demo-mysql");
    }

    #[test]
    fn dangling_images_start_ticked_and_are_shown_by_short_id() {
        let json = df(&image(&img_id(10), NONE, NONE, "0", "1GB"), "", "");
        let (src, _) = source(move |args| match argv(args).as_slice() {
            ["context", "inspect"] => ok(CONTEXT),
            _ => ok(&json),
        });
        let rows = detect(&src);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, DANGLING_ID);
        assert!(rows[0].pre_ticked);
        assert_eq!(
            rows[0].docker.as_ref().unwrap().items,
            [DockerItem { id: img_id(10), labels: vec!["aaaaaaaaaaaa".into()] }]
        );
    }

    #[test]
    fn detect_only_reads_and_every_command_is_pinned_and_clean() {
        let (src, calls) = source(recorded);
        detect(&src);
        let calls = calls.lock().unwrap();
        let args: Vec<Vec<&str>> = calls.iter().map(|c| argv(&c.args)).collect();
        assert_eq!(
            args,
            [vec!["context", "inspect"], vec!["--context=desktop-linux", "system", "df", "-v", "--format", "json"]],
            "a scan reads; it never removes"
        );
        for c in calls.iter() {
            assert_eq!(c.cwd, Path::new(r"C:\Windows"));
            assert_eq!(c.removed, ["DOCKER_", "BUILDX_"]);
            assert_eq!(c.env, [("NoDefaultCurrentDirectoryInExePath".to_string(), "1".to_string())]);
        }
    }

    #[test]
    fn a_stopped_engine_or_remote_context_is_one_grey_row() {
        let cases: Vec<(Box<Answer>, &str)> = vec![
            (
                Box::new(|a: &[String]| {
                    if a[0] == "context" {
                        ok(CONTEXT)
                    } else {
                        fail("failed to connect to the docker API at npipe:////./pipe/dockerDesktopLinuxEngine")
                    }
                }),
                NOT_RUNNING,
            ),
            (
                Box::new(|a: &[String]| if a[0] == "context" { ok(CONTEXT) } else { fail("unknown flag: --format") }),
                "Docker can't be read: unknown flag: --format",
            ),
            (Box::new(|_: &[String]| ok(ctx_json("box", "ssh://me@box").as_bytes())), "Remote Docker context, skipped"),
            (Box::new(|_: &[String]| fail("context not found")), BAD_CONTEXT),
            (
                Box::new(|a: &[String]| if a[0] == "context" { ok(CONTEXT) } else { Err(ProcError::TimedOut) }),
                "Docker didn't answer within 60 s",
            ),
            (
                Box::new(|a: &[String]| if a[0] == "context" { ok(CONTEXT) } else { ok(b"[]") }),
                UNREADABLE,
            ),
        ];
        for (answer, reason) in cases {
            let (src, _) = with(true, Some(r"C:\Windows"), answer);
            let rows = detect(&src);
            assert_eq!(rows.len(), 1, "{reason}");
            let c = &rows[0];
            assert_eq!(c.id, ENGINE_ID);
            assert!(!c.eligible && !c.pre_ticked);
            assert_eq!(c.reason.as_deref(), Some(reason));
            assert_eq!(c.size, Some(0), "never shown as measuring");
        }
    }

    #[test]
    fn no_safe_folder_means_nothing_runs() {
        let (src, calls) = with(true, None, Box::new(recorded));
        let rows = detect(&src);
        assert_eq!(rows[0].reason.as_deref(), Some("Can't find a safe folder to run docker in"));
        assert!(calls.lock().unwrap().is_empty());
    }

    #[test]
    fn a_cancelled_scan_runs_nothing() {
        let (src, calls) = source(recorded);
        let stats = WalkStats::default();
        let cancel = AtomicBool::new(true);
        let ctx = ScanCtx { now: 0, age_days: 30, cancel: &cancel, stats: &stats };
        src.detect(&ctx, &|_| panic!("nothing found"));
        assert!(calls.lock().unwrap().is_empty());
    }

    // -------------------------------------------------------------- clean

    /// The recorded engine (or `df_v`), with `system df` totals going down by
    /// `freed` after the first read, and every removal answered by `remove`.
    fn engine_freeing(
        df_v: Vec<u8>,
        freed: u64,
        remove: impl Fn(&[String]) -> Result<Output, ProcError> + Send + Sync + 'static,
    ) -> (DockerSource, Calls) {
        let reads = Mutex::new(0usize);
        source(move |args| match argv(args).as_slice() {
            ["context", "inspect"] => ok(CONTEXT),
            [_, "system", "df", "-v", "--format", "json"] => ok(&df_v),
            [_, "system", "df", "--format", "json"] => {
                let mut n = reads.lock().unwrap();
                *n += 1;
                let bytes = if *n == 1 { 10_000_000_000 } else { 10_000_000_000 - freed };
                ok(format!("{{\"Type\":\"Images\",\"Size\":\"{bytes}B\"}}\n").as_bytes())
            }
            _ => remove(args),
        })
    }

    fn scanned(id: &str) -> Candidate {
        let (src, _) = source(recorded);
        detect(&src).into_iter().find(|c| c.id == id || c.folder == id).unwrap_or_else(|| panic!("{id}"))
    }

    /// The commands that weren't reads.
    fn removals(calls: &Calls) -> Vec<Call> {
        calls
            .lock()
            .unwrap()
            .iter()
            .filter(|c| !(c.args[0] == "context" || c.args.get(1).is_some_and(|s| s == "system")))
            .cloned()
            .collect()
    }

    fn removal_args(calls: &Calls) -> Vec<Vec<String>> {
        removals(calls).into_iter().map(|c| c.args).collect()
    }

    fn strings(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn every_removal_is_exactly_what_the_dialog_listed() {
        // Each row, the one command it may run, exactly.
        let cases = [
            ("demo-mysql", 32_800, strings(&["--context=desktop-linux", "rm", "--", MYSQL])),
            (UNUSED_ID, 333_300, strings(&["--context=desktop-linux", "rmi", "--no-prune", "--", IMG])),
            (BUILD_CACHE_ID, 53_560, strings(&["--context=desktop-linux", "buildx", "prune", "-f", "--builder=desktop-linux"])),
        ];
        for (id, freed, want) in cases {
            let c = scanned(id);
            let (src, calls) = engine_freeing(DF_V.to_vec(), freed, |_| ok(b""));
            assert_eq!(src.clean(&c, false), CleanOutcome::Freed { bytes: freed }, "{id}");
            assert_eq!(removal_args(&calls), [want], "{id}");
        }
    }

    #[test]
    fn the_build_cache_prune_is_pinned_to_the_contexts_own_builder() {
        let c = scanned(BUILD_CACHE_ID);
        let (src, calls) = engine_freeing(DF_V.to_vec(), 1, |_| ok(b""));
        src.clean(&c, false);
        let r = removals(&calls);
        assert_eq!(r.len(), 1);
        assert!(r[0].args.contains(&"--builder=desktop-linux".to_string()), "{:?}", r[0].args);
        assert_eq!(r[0].removed, ["DOCKER_", "BUILDX_"], "no inherited BUILDX_BUILDER");
    }

    #[test]
    fn dangling_images_go_by_their_ids_never_a_prune() {
        let json = df(&[image(&img_id(1), NONE, NONE, "0", "1GB"), image(&img_id(2), NONE, NONE, "0", "1GB")].join(","), "", "");
        let j = json.clone();
        let (src, _) = source(move |args| match argv(args).as_slice() {
            ["context", "inspect"] => ok(CONTEXT),
            _ => ok(&j),
        });
        let c = detect(&src).remove(0);
        let (src, calls) = engine_freeing(json, 2_000_000_000, |_| ok(b""));
        assert_eq!(src.clean(&c, false), CleanOutcome::Freed { bytes: 2_000_000_000 });
        assert_eq!(
            removal_args(&calls),
            [
                strings(&["--context=desktop-linux", "rmi", "--no-prune", "--", &img_id(1)]),
                strings(&["--context=desktop-linux", "rmi", "--no-prune", "--", &img_id(2)]),
            ]
        );
    }

    #[test]
    fn only_what_is_still_there_unchanged_is_removed() {
        // Shown: app (v1) and old (1). Now: app gained a tag, old is gone,
        // and new (never shown) is unused too.
        let shown = Candidate {
            docker: Some(DockerRef {
                context: "desktop-linux".into(),
                endpoint: "npipe:////./pipe/dockerDesktopLinuxEngine".into(),
                items: vec![
                    DockerItem { id: img_id(1), labels: vec!["app:v1".into()] },
                    DockerItem { id: img_id(2), labels: vec!["keep:1".into()] },
                    DockerItem { id: img_id(3), labels: vec!["old:1".into()] },
                ],
            }),
            ..scanned(UNUSED_ID)
        };
        let now = df(
            &[
                image(&img_id(1), "app", "v1", "0", "1MB"),
                image(&img_id(1), "app", "v2", "0", "1MB"),
                image(&img_id(2), "keep", "1", "0", "2MB"),
                image(&img_id(4), "new", "1", "0", "4MB"),
            ]
            .join(","),
            "",
            "",
        );
        let (src, calls) = engine_freeing(now, 2_000_000, |_| ok(b""));
        assert_eq!(src.clean(&shown, false), CleanOutcome::Freed { bytes: 2_000_000 });
        assert_eq!(
            removal_args(&calls),
            [strings(&["--context=desktop-linux", "rmi", "--no-prune", "--", &img_id(2)])],
            "re-tagged, gone and never-shown images are left alone"
        );
    }

    #[test]
    fn an_image_now_in_use_or_untagged_is_left_alone() {
        let shown = scanned(UNUSED_ID);
        let in_use = String::from_utf8_lossy(DF_V)
            .replacen(r#""Containers": "0""#, r#""Containers": "1""#, 1)
            .into_bytes();
        let (src, calls) = engine_freeing(in_use, 0, |_| ok(b""));
        assert!(matches!(src.clean(&shown, false), CleanOutcome::Skipped { .. }));
        assert!(removals(&calls).is_empty());

        // Untagged since the scan: it is dangling now, not the image shown.
        let untagged = String::from_utf8_lossy(DF_V)
            .replacen(r#""Repository": "node""#, r#""Repository": "<none>""#, 1)
            .replacen(r#""Tag": "24-alpine""#, r#""Tag": "<none>""#, 1)
            .into_bytes();
        let (src, calls) = engine_freeing(untagged, 0, |_| ok(b""));
        assert!(matches!(src.clean(&shown, false), CleanOutcome::Skipped { .. }));
        assert!(removals(&calls).is_empty());
    }

    #[test]
    fn a_dangling_image_tagged_since_the_scan_is_left_alone() {
        let json = df(&image(&img_id(1), NONE, NONE, "0", "1GB"), "", "");
        let j = json.clone();
        let (src, _) = source(move |args| match argv(args).as_slice() {
            ["context", "inspect"] => ok(CONTEXT),
            _ => ok(&j),
        });
        let c = detect(&src).remove(0);
        assert_eq!(c.id, DANGLING_ID);
        let tagged = df(&image(&img_id(1), "keep", "1", "0", "1GB"), "", "");
        let (src, calls) = engine_freeing(tagged, 0, |_| ok(b""));
        assert!(matches!(src.clean(&c, false), CleanOutcome::Skipped { .. }));
        assert!(removals(&calls).is_empty());
    }

    #[test]
    fn a_container_row_acts_only_on_its_own_container() {
        // The row is demo-mysql, but its items name another stopped container
        // that exists: neither is removed.
        let mut c = scanned("demo-mysql");
        let other = scanned("web-auth-e2e-1").docker.unwrap().items;
        c.docker.as_mut().unwrap().items = other;
        let (src, calls) = engine_freeing(DF_V.to_vec(), 0, |_| ok(b""));
        assert!(matches!(src.clean(&c, false), CleanOutcome::Skipped { .. }));
        assert!(removals(&calls).is_empty());
    }

    #[test]
    fn an_image_tagged_in_several_repositories_is_reported_not_forced() {
        let json = df(
            &[
                image(&img_id(1), "app", "1", "0", "1MB"),
                image(&img_id(1), "registry.example.com:5000/app", "1", "0", "1MB"),
                image(&img_id(2), "solo", "1", "0", "2MB"),
            ]
            .join(","),
            "",
            "",
        );
        let j = json.clone();
        let (src, _) = source(move |args| match argv(args).as_slice() {
            ["context", "inspect"] => ok(CONTEXT),
            _ => ok(&j),
        });
        let c = detect(&src).remove(0);
        assert_eq!(c.id, UNUSED_ID);
        let (src, calls) = engine_freeing(json, 2_000_000, |_| ok(b""));
        assert_eq!(
            src.clean(&c, false),
            CleanOutcome::Partial {
                freed: 2_000_000,
                reason: "111111111111 is tagged in several repositories; remove it in Docker".into(),
            }
        );
        assert_eq!(removal_args(&calls), [strings(&["--context=desktop-linux", "rmi", "--no-prune", "--", &img_id(2)])]);
    }

    #[test]
    fn repositories_are_told_apart_from_tags_and_registry_ports() {
        let shown = |labels: &[&str]| DockerRef {
            context: "c".into(),
            endpoint: "e".into(),
            items: vec![DockerItem { id: "x".into(), labels: labels.iter().map(|s| s.to_string()).collect() }],
        };
        assert!(!in_several_repositories(&shown(&["app:1", "app:latest"]), "x"));
        assert!(!in_several_repositories(&shown(&["host:5000/app:1", "host:5000/app:2"]), "x"));
        assert!(!in_several_repositories(&shown(&["host:5000/app"]), "x"), "a digest-only label is its repository");
        assert!(in_several_repositories(&shown(&["app:1", "other:1"]), "x"));
        assert!(in_several_repositories(&shown(&["app:1", "host:5000/app:1"]), "x"));
    }

    #[test]
    fn nothing_left_or_a_changed_context_skips_without_removing() {
        let mut c = scanned("demo-mysql");
        c.id = format!("{CONTAINER_PREFIX}{}", hex(9));
        c.docker.as_mut().unwrap().items = vec![DockerItem { id: hex(9), labels: vec!["x".into()] }];
        let (src, calls) = engine_freeing(DF_V.to_vec(), 0, |_| ok(b""));
        assert!(matches!(src.clean(&c, false), CleanOutcome::Skipped { .. }));
        assert!(removals(&calls).is_empty());

        // An id the row didn't show is never acted on, even if it exists.
        let mut c = scanned("demo-mysql");
        c.docker.as_mut().unwrap().items = vec![];
        let (src, calls) = engine_freeing(DF_V.to_vec(), 0, |_| ok(b""));
        assert!(matches!(src.clean(&c, false), CleanOutcome::Skipped { .. }));
        assert!(removals(&calls).is_empty());

        let mut c = scanned(UNUSED_ID);
        c.docker.as_mut().unwrap().context = "other".into();
        let (src, calls) = engine_freeing(DF_V.to_vec(), 0, |_| ok(b""));
        assert_eq!(src.clean(&c, false), CleanOutcome::Skipped { reason: "Docker context changed since the scan".into() });
        assert!(removals(&calls).is_empty());

        let mut c = scanned(UNUSED_ID);
        c.docker.as_mut().unwrap().endpoint = "npipe:////./pipe/other".into();
        let (src, calls) = engine_freeing(DF_V.to_vec(), 0, |_| ok(b""));
        assert!(matches!(src.clean(&c, false), CleanOutcome::Skipped { .. }));
        assert!(removals(&calls).is_empty());
    }

    #[test]
    fn a_container_running_again_is_skipped() {
        let c = scanned("demo-mysql");
        let running = String::from_utf8_lossy(DF_V).replacen(r#""State": "exited""#, r#""State": "running""#, 1).into_bytes();
        let (src, calls) = engine_freeing(running, 0, |_| ok(b""));
        assert!(matches!(src.clean(&c, false), CleanOutcome::Skipped { .. }));
        assert!(removals(&calls).is_empty());
    }

    #[test]
    fn a_dry_run_reads_and_removes_nothing() {
        let c = scanned(UNUSED_ID);
        let (src, calls) = engine_freeing(DF_V.to_vec(), 0, |_| panic!("nothing runs"));
        assert_eq!(src.clean(&c, true), CleanOutcome::DryRun { bytes: 333_300, note: None });
        assert!(removals(&calls).is_empty());
    }

    #[test]
    fn failures_are_reported_per_id() {
        let two = df(&[image(&img_id(1), "a", "1", "0", "1MB"), image(&img_id(2), "b", "1", "0", "1MB")].join(","), "", "");
        let shown = Candidate {
            docker: Some(DockerRef {
                context: "desktop-linux".into(),
                endpoint: "npipe:////./pipe/dockerDesktopLinuxEngine".into(),
                items: vec![
                    DockerItem { id: img_id(1), labels: vec!["a:1".into()] },
                    DockerItem { id: img_id(2), labels: vec!["b:1".into()] },
                ],
            }),
            ..scanned(UNUSED_ID)
        };
        let second = img_id(2);
        let (src, _) = engine_freeing(two, 1_000_000, move |args| {
            if args.last() == Some(&second) {
                fail("Error response from daemon: conflict: unable to delete (must be forced)")
            } else {
                ok(b"")
            }
        });
        assert_eq!(
            src.clean(&shown, false),
            CleanOutcome::Partial {
                freed: 1_000_000,
                reason: "docker rmi failed (exit code 1): Error response from daemon: conflict: unable to delete (must be forced)".into(),
            }
        );

        let (src, _) = engine_freeing(DF_V.to_vec(), 0, |_| fail("Error response from daemon: busy"));
        assert_eq!(
            src.clean(&scanned("demo-mysql"), false),
            CleanOutcome::Failed { reason: "docker rm failed (exit code 1): Error response from daemon: busy".into() }
        );
    }

    #[test]
    fn unreadable_totals_before_means_nothing_runs() {
        let c = scanned("demo-mysql");
        let (src, calls) = source(|args| match argv(args).as_slice() {
            ["context", "inspect"] => ok(CONTEXT),
            [_, "system", "df", "-v", "--format", "json"] => ok(DF_V),
            [_, "system", "df", "--format", "json"] => fail("boom"),
            _ => ok(b""),
        });
        assert_eq!(src.clean(&c, false), CleanOutcome::Skipped { reason: "Docker can't be read right now".into() });
        assert!(removals(&calls).is_empty());
    }

    #[test]
    fn a_refused_or_foreign_row_is_never_cleaned() {
        let (src, calls) = source(recorded);
        let mut c = scanned("demo-mysql");
        c.eligible = false;
        assert!(matches!(src.clean(&c, false), CleanOutcome::Skipped { .. }));
        let mut c = scanned("demo-mysql");
        c.docker = None;
        assert!(matches!(src.clean(&c, false), CleanOutcome::Skipped { .. }));
        assert!(removals(&calls).is_empty());
    }

    #[test]
    fn containers_go_before_images_and_the_build_cache_last() {
        assert!(clean_rank(&format!("{CONTAINER_PREFIX}x")) < clean_rank(DANGLING_ID));
        assert_eq!(clean_rank(DANGLING_ID), clean_rank(UNUSED_ID));
        assert!(clean_rank(UNUSED_ID) < clean_rank(BUILD_CACHE_ID));
        assert!(clean_rank(ENGINE_ID) > clean_rank(BUILD_CACHE_ID));
    }
}
