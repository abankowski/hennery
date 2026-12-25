//! The adapter manifest (distribution spec §3.1): the pinned Node runtime
//! and adapter packages, per platform, with their digests. One manifest is
//! compiled into each binary; `hennery-pins` generates it from the lockfiles
//! under `adapters/`, and the Nix flake (7e) reads the same file.

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

/// The manifest this binary pins.
pub const EMBEDDED: &str = include_str!("../../manifest.json");

/// The only schema this binary reads.
pub const SCHEMA: u32 = 1;

/// Where every pinned package comes from; a mirror replaces this prefix
/// (decision 7), the digests stay the manifest's.
pub const NPM_REGISTRY: &str = "https://registry.npmjs.org/";

/// Where every pinned Node archive comes from; a mirror replaces this prefix.
pub const NODE_DIST: &str = "https://nodejs.org/dist/";

/// A host platform the managed runtime supports (distribution §1, §1.1).
/// Linux means glibc: the Node builds and the Claude CLI are glibc builds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Platform {
    DarwinArm64,
    LinuxX64,
    LinuxArm64,
}

impl Platform {
    pub const ALL: [Platform; 3] = [Platform::DarwinArm64, Platform::LinuxArm64, Platform::LinuxX64];

    /// The manifest's key, and Node's own name for the platform.
    pub fn key(self) -> &'static str {
        match self {
            Platform::DarwinArm64 => "darwin-arm64",
            Platform::LinuxX64 => "linux-x64",
            Platform::LinuxArm64 => "linux-arm64",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.key() == key)
    }

    /// npm's `os`, `cpu` and `libc` for the platform (`libc` only on Linux).
    pub fn npm(self) -> (&'static str, &'static str, Option<&'static str>) {
        match self {
            Platform::DarwinArm64 => ("darwin", "arm64", None),
            Platform::LinuxX64 => ("linux", "x64", Some("glibc")),
            Platform::LinuxArm64 => ("linux", "arm64", Some("glibc")),
        }
    }

    /// The platform this process runs on, if the runtime supports it.
    pub fn current() -> Option<Self> {
        match (std::env::consts::OS, std::env::consts::ARCH) {
            ("macos", "aarch64") => Some(Platform::DarwinArm64),
            ("linux", "x86_64") => Some(Platform::LinuxX64),
            ("linux", "aarch64") => Some(Platform::LinuxArm64),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub schema: u32,
    pub node: Node,
    pub adapters: BTreeMap<String, Adapter>,
    /// How a forget calls the bundled Codex's `app-server` (plan 9d
    /// decision 9): pinned for one Codex version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_app_server: Option<CodexAppServer>,
    /// The programs an owner may turn on per host (redesign 2026-12 §9.1):
    /// not in the pinned set, downloaded when turned on. Absent means none.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub programs: BTreeMap<String, Program>,
}

/// A native program an owner may turn on for a host (redesign 2026-12
/// §9.1, `grok`): one npm package per platform, holding the program
/// brotli-compressed, as xAI publishes it. The host runs the decompressed
/// program by its absolute path; no Node, no script.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Program {
    /// The package the version is pinned by (`@xai-official/grok`), never
    /// installed: it is a launcher with an install script.
    pub package: String,
    /// An exact version, e.g. `1.0.116`.
    pub version: String,
    /// What the host starts the program with to speak ACP over stdio,
    /// e.g. `agent --no-leader stdio`.
    pub args: Vec<String>,
    pub platforms: BTreeMap<String, ProgramFile>,
}

/// The platform package of a `Program`, and the program inside it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProgramFile {
    /// The platform package, e.g. `@xai-official/grok-linux-x64`.
    pub package: String,
    pub url: String,
    /// The registry's SRI digest, `sha512-…`.
    pub integrity: String,
    /// Bytes of the tarball: a download is cut off past it.
    pub archive_size: u64,
    /// Bytes of its files once extracted.
    pub unpacked_size: u64,
    /// The compressed program inside the package, e.g. `bin/grok.br`.
    pub compressed: String,
    /// SHA-256, hex, of the decompressed program: what the host checks
    /// before it runs anything.
    pub sha256: String,
    /// Bytes of the decompressed program: decompression stops past it.
    pub size: u64,
}

/// The placeholder `params_shape` holds where the thread id goes.
pub const THREAD_ID_PLACEHOLDER: &str = "{thread_id}";

/// The call shape of Codex's `thread/delete`, pinned for one Codex version
/// (plan 9d decision 9). A forget runs the app-server only when its
/// `--version` is `codex_version`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CodexAppServer {
    /// The Codex version (`@openai/codex` in the codex adapter's lockfile)
    /// this shape was read from, e.g. `0.155.1`.
    pub codex_version: String,
    /// The bundled CLI's launcher, relative to the codex adapter's directory
    /// in a set; run as `<node> <bin> app-server`, as codex-acp runs it.
    pub bin: String,
    /// `initialize`'s params, sent as they are.
    pub initialize: AppServerInitialize,
    /// `thread/delete`.
    pub delete_method: String,
    /// The delete's params: one key whose value is `{thread_id}`.
    pub params_shape: BTreeMap<String, String>,
}

/// `initialize`'s params (Codex's `v1::InitializeParams`): the client's name
/// only. Codex's `initialize` has no protocol version; the pinned Codex
/// version stands for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct AppServerInitialize {
    pub client_info: AppServerClientInfo,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppServerClientInfo {
    pub name: String,
    pub title: String,
    pub version: String,
}

impl CodexAppServer {
    /// Every rule the shape must keep.
    pub fn validate(&self) -> Result<()> {
        if !is_version(&self.codex_version) {
            bail!("codex_app_server: Codex version {:?} is not x.y.z", self.codex_version);
        }
        check_relative_path(&self.bin).context("codex_app_server: bin")?;
        if !self.bin.starts_with("node_modules/") {
            bail!("codex_app_server: bin {:?} is not under node_modules/", self.bin);
        }
        if self.delete_method != "thread/delete" {
            bail!(
                "codex_app_server: delete_method {:?} is not thread/delete",
                self.delete_method
            );
        }
        let placeholders = self
            .params_shape
            .values()
            .filter(|v| v.as_str() == THREAD_ID_PLACEHOLDER)
            .count();
        if self.params_shape.len() != 1 || placeholders != 1 {
            bail!("codex_app_server: params_shape is not one key holding {THREAD_ID_PLACEHOLDER}");
        }
        let info = &self.initialize.client_info;
        if [&info.name, &info.title, &info.version].iter().any(|s| s.is_empty()) {
            bail!("codex_app_server: an empty clientInfo field");
        }
        Ok(())
    }

    /// The delete's params for `thread_id`.
    pub fn params(&self, thread_id: &str) -> serde_json::Map<String, serde_json::Value> {
        self.params_shape
            .iter()
            .map(|(key, value)| {
                let value = if value == THREAD_ID_PLACEHOLDER {
                    thread_id.to_string()
                } else {
                    value.clone()
                };
                (key.clone(), serde_json::Value::String(value))
            })
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Node {
    /// Without the `v`, e.g. `24.21.0`.
    pub version: String,
    pub platforms: BTreeMap<String, NodeArchive>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NodeArchive {
    pub url: String,
    /// Hex, from Node's signed `SHASUMS256.txt`.
    pub sha256: String,
    /// Bytes of the archive: a download is cut off past it.
    pub archive_size: u64,
    /// Bytes of `bin/node`, the only file taken from the archive.
    pub node_size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Adapter {
    pub package: String,
    pub version: String,
    /// The script Node runs, relative to the set, e.g.
    /// `node_modules/@agentclientprotocol/claude-agent-acp/dist/index.js`.
    pub entry: String,
    pub platforms: BTreeMap<String, Vec<File>>,
}

/// One package tarball, extracted at `path` with its first component
/// stripped.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct File {
    /// Its lockfile path, e.g. `node_modules/zod`.
    pub path: String,
    pub url: String,
    /// The registry's SRI digest, `sha512-…`.
    pub integrity: String,
    /// Bytes of the tarball: a download is cut off past it.
    pub archive_size: u64,
    /// Bytes of its files once extracted (the registry's `unpackedSize`).
    pub unpacked_size: u64,
    /// Part of the agent's bundled CLI: skipped when `--use-cli` names one.
    #[serde(default, skip_serializing_if = "is_false")]
    pub cli: bool,
    /// The package needs an install script. The generator never writes
    /// one (it fails instead); the installer refuses an entry that has it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub install_script: bool,
}

fn is_false(b: &bool) -> bool {
    !*b
}

impl Manifest {
    /// Parse and validate a manifest.
    pub fn parse(text: &str) -> Result<Self> {
        let manifest: Manifest = serde_json::from_str(text).context("parse the adapter manifest")?;
        manifest.validate()?;
        Ok(manifest)
    }

    /// The manifest compiled into this binary. A debug build takes the file
    /// `HENNERY_ADAPTER_MANIFEST` names instead, for a test that serves its
    /// own packages; a release build never reads one.
    pub fn embedded() -> Self {
        match Self::embedded_text() {
            std::borrow::Cow::Borrowed(text) => {
                Self::parse(text).expect("the embedded adapter manifest is valid (tested)")
            }
            std::borrow::Cow::Owned(text) => {
                Self::parse(&text).expect("HENNERY_ADAPTER_MANIFEST names a valid manifest")
            }
        }
    }

    /// The text `embedded` parses: what `hash_of` is taken over.
    pub fn embedded_text() -> std::borrow::Cow<'static, str> {
        if cfg!(debug_assertions)
            && let Some(path) = std::env::var_os("HENNERY_ADAPTER_MANIFEST")
            && let Ok(text) = std::fs::read_to_string(&path)
        {
            return std::borrow::Cow::Owned(text);
        }
        std::borrow::Cow::Borrowed(EMBEDDED)
    }

    /// The manifest as the generator writes it: two-space indented JSON and
    /// a final newline.
    pub fn to_json(&self) -> String {
        let mut text = serde_json::to_string_pretty(self).expect("a manifest serialises");
        text.push('\n');
        text
    }

    /// Every rule a manifest must keep, whoever wrote it.
    pub fn validate(&self) -> Result<()> {
        if self.schema != SCHEMA {
            bail!("adapter manifest schema {} (this binary reads {SCHEMA})", self.schema);
        }
        if !is_version(&self.node.version) {
            bail!("Node version {:?} is not x.y.z", self.node.version);
        }
        let keys: BTreeSet<&str> = Platform::ALL.iter().map(|p| p.key()).collect();
        let node_keys: BTreeSet<&str> = self.node.platforms.keys().map(String::as_str).collect();
        if node_keys != keys {
            bail!("Node lists platforms {node_keys:?}, not {keys:?}");
        }
        for (platform, archive) in &self.node.platforms {
            let expected = format!("{NODE_DIST}v{v}/node-v{v}-{platform}.tar.gz", v = self.node.version);
            if archive.url != expected {
                bail!("Node for {platform}: url {:?}, expected {expected:?}", archive.url);
            }
            if archive.sha256.len() != 64 || !archive.sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
                bail!("Node for {platform}: sha256 is not 64 hex digits");
            }
            if archive.archive_size == 0 || archive.node_size == 0 {
                bail!("Node for {platform}: a size is zero");
            }
        }
        if self.adapters.is_empty() {
            bail!("the manifest pins no adapter");
        }
        if let Some(app_server) = &self.codex_app_server {
            if !self.adapters.contains_key(crate::agent_home::CODEX) {
                bail!("codex_app_server is pinned, but no codex adapter is");
            }
            app_server.validate()?;
        }
        for (name, adapter) in &self.adapters {
            if !is_agent_name(name) {
                bail!("adapter name {name:?} is not lowercase letters, digits and dashes");
            }
            let package_path = format!("node_modules/{}", adapter.package);
            check_relative_path(&adapter.entry).with_context(|| format!("{name}: entry"))?;
            if !adapter.entry.starts_with(&format!("{package_path}/")) {
                bail!("{name}: entry {:?} is not inside {package_path}", adapter.entry);
            }
            let adapter_keys: BTreeSet<&str> = adapter.platforms.keys().map(String::as_str).collect();
            if adapter_keys != keys {
                bail!("{name} lists platforms {adapter_keys:?}, not {keys:?}");
            }
            for (platform, files) in &adapter.platforms {
                let mut paths = BTreeSet::new();
                for file in files {
                    check_file(file).with_context(|| format!("{name} on {platform}: {}", file.path))?;
                    if !paths.insert(file.path.as_str()) {
                        bail!("{name} on {platform}: {} is listed twice", file.path);
                    }
                }
                if !paths.contains(package_path.as_str()) {
                    bail!("{name} on {platform}: the adapter package itself is missing");
                }
                if !files.iter().any(|f| f.cli) {
                    bail!("{name} on {platform}: no file is marked as the agent CLI");
                }
                // A path inside another is a package nested in its parent's
                // `node_modules`; anything else nested would overlap it.
                for path in &paths {
                    for other in &paths {
                        if path != other
                            && other.starts_with(&format!("{path}/"))
                            && !other[path.len() + 1..].starts_with("node_modules/")
                        {
                            bail!("{name} on {platform}: {other} overlaps {path}");
                        }
                    }
                }
            }
        }
        for (name, program) in &self.programs {
            if !is_agent_name(name) {
                bail!("program name {name:?} is not lowercase letters, digits and dashes");
            }
            if self.adapters.contains_key(name) {
                bail!("{name} is pinned as an adapter and as a program");
            }
            if program.package.is_empty() || !is_version(&program.version) {
                bail!("program {name}: version {:?} is not x.y.z", program.version);
            }
            if program.args.is_empty() || program.args.iter().any(|a| a.is_empty() || a.contains('\0')) {
                bail!("program {name}: no arguments, or an empty one");
            }
            let program_keys: BTreeSet<&str> = program.platforms.keys().map(String::as_str).collect();
            if program_keys != keys {
                bail!("program {name} lists platforms {program_keys:?}, not {keys:?}");
            }
            for (platform, file) in &program.platforms {
                check_program_file(file).with_context(|| format!("program {name} on {platform}"))?;
            }
        }
        Ok(())
    }

    /// SHA-256 of the manifest's text, hex: what `doctor` reports.
    pub fn hash_of(text: &str) -> String {
        hex::encode(Sha256::digest(text.as_bytes()))
    }
}

fn check_file(file: &File) -> Result<()> {
    check_relative_path(&file.path)?;
    if !file.path.starts_with("node_modules/") {
        bail!("path is not under node_modules/");
    }
    if !file.url.starts_with(NPM_REGISTRY) || file.url.contains('?') || file.url.contains('#') {
        bail!("url {:?} is not a plain {NPM_REGISTRY} URL", file.url);
    }
    sri_sha512(&file.integrity)?;
    if file.archive_size == 0 {
        bail!("archive_size is zero");
    }
    Ok(())
}

fn check_program_file(file: &ProgramFile) -> Result<()> {
    if file.package.is_empty() {
        bail!("no package");
    }
    if !file.url.starts_with(NPM_REGISTRY) || file.url.contains('?') || file.url.contains('#') {
        bail!("url {:?} is not a plain {NPM_REGISTRY} URL", file.url);
    }
    sri_sha512(&file.integrity)?;
    if file.archive_size == 0 || file.unpacked_size == 0 || file.size == 0 {
        bail!("a size is zero");
    }
    check_relative_path(&file.compressed).context("compressed")?;
    if file.sha256.len() != 64 || !file.sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!("sha256 is not 64 hex digits");
    }
    Ok(())
}

/// The 64 bytes of an SRI `sha512-<base64>` digest.
pub fn sri_sha512(integrity: &str) -> Result<[u8; 64]> {
    use base64::Engine;
    let encoded = integrity
        .strip_prefix("sha512-")
        .with_context(|| format!("integrity {integrity:?} is not sha512"))?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .with_context(|| format!("integrity {integrity:?} is not base64"))?;
    bytes
        .try_into()
        .map_err(|_| anyhow::anyhow!("integrity {integrity:?} is not 64 bytes"))
}

/// A relative path of normal components only, `/`-separated: no root, no
/// `.` or `..`, no empty component, no backslash.
pub fn check_relative_path(path: &str) -> Result<()> {
    let plain = !path.is_empty()
        && !path.contains('\\')
        && !path.contains('\0')
        && path.split('/').all(|c| !c.is_empty() && c != "." && c != "..");
    if !plain {
        bail!("{path:?} is not a plain relative path");
    }
    Ok(())
}

fn is_version(v: &str) -> bool {
    let parts: Vec<&str> = v.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

/// An agent name as `hello.agents` and `--use-cli` spell it.
pub fn is_agent_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 32
        && name.as_bytes()[0].is_ascii_lowercase()
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_embedded_manifest_is_valid_and_pins_both_agents_everywhere() {
        let manifest = Manifest::embedded();
        assert_eq!(manifest.schema, 1);
        assert_eq!(
            manifest.adapters.keys().map(String::as_str).collect::<Vec<_>>(),
            ["claude", "codex"]
        );
        assert_eq!(
            manifest.adapters["claude"].package,
            "@agentclientprotocol/claude-agent-acp"
        );
        assert_eq!(manifest.adapters["codex"].package, "@agentclientprotocol/codex-acp");
        for platform in Platform::ALL {
            for adapter in manifest.adapters.values() {
                let files = &adapter.platforms[platform.key()];
                assert!(files.iter().all(|f| f.unpacked_size > 0 && !f.install_script));
            }
        }
        // As the generator writes it: re-serialising changes nothing.
        assert_eq!(manifest.to_json(), EMBEDDED);
    }

    #[test]
    fn the_embedded_claude_cli_is_the_glibc_build_only() {
        let manifest = Manifest::embedded();
        let claude = &manifest.adapters["claude"];
        for platform in Platform::ALL {
            let cli: Vec<&str> = claude.platforms[platform.key()]
                .iter()
                .filter(|f| f.cli)
                .map(|f| f.path.as_str())
                .collect();
            assert_eq!(
                cli,
                [format!(
                    "node_modules/@anthropic-ai/claude-agent-sdk-{}",
                    platform.key()
                )],
                "{platform:?}"
            );
        }
    }

    #[test]
    fn paths_must_be_plain_and_relative() {
        for good in ["node_modules/zod", "node_modules/@a/b/node_modules/c"] {
            check_relative_path(good).unwrap();
        }
        for bad in ["", "/abs", "a/../b", "./a", "a//b", "a/", "..", "a\\b", "a/./b"] {
            assert!(check_relative_path(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_manifest_off_its_registry_or_with_a_short_digest_is_refused() {
        let good = Manifest::embedded();
        let mut off = good.clone();
        off.adapters
            .get_mut("codex")
            .unwrap()
            .platforms
            .get_mut("linux-x64")
            .unwrap()[0]
            .url = "https://registry.example/zod.tgz".into();
        assert!(format!("{:#}", off.validate().unwrap_err()).contains("not a plain"));
        let mut short = good.clone();
        short
            .adapters
            .get_mut("codex")
            .unwrap()
            .platforms
            .get_mut("linux-x64")
            .unwrap()[0]
            .integrity = "sha512-AAAA".into();
        assert!(format!("{:#}", short.validate().unwrap_err()).contains("64 bytes"));
        let mut node = good.clone();
        node.node.platforms.get_mut("darwin-arm64").unwrap().url = "http://nodejs.org/dist/x.tar.gz".into();
        assert!(node.validate().is_err());
        let mut schema = good;
        schema.schema = 2;
        assert!(schema.validate().is_err());
    }

    /// Plan 9d decision 9: the embedded manifest pins `thread/delete`'s call
    /// shape for the Codex its codex adapter bundles.
    #[test]
    fn the_embedded_manifest_pins_codexs_delete_for_its_bundled_version() {
        let manifest = Manifest::embedded();
        let pin = manifest.codex_app_server.as_ref().expect("pinned");
        assert!(!pin.codex_version.is_empty());
        assert_eq!(pin.bin, "node_modules/@openai/codex/bin/codex.js");
        assert_eq!(pin.delete_method, "thread/delete");
        assert_eq!(
            serde_json::Value::Object(pin.params("0b9c1d2e-3f40-4a5b-8c6d-7e8f90a1b2c3")),
            serde_json::json!({ "threadId": "0b9c1d2e-3f40-4a5b-8c6d-7e8f90a1b2c3" })
        );
        assert_eq!(
            serde_json::to_value(&pin.initialize).unwrap(),
            serde_json::json!({ "clientInfo": { "name": "hennery", "title": "hennery", "version": "1" } })
        );
        // The bundled launcher is a file of the pinned `@openai/codex`.
        for platform in Platform::ALL {
            let files = &manifest.adapters["codex"].platforms[platform.key()];
            assert!(files.iter().any(|f| pin.bin.starts_with(&format!("{}/", f.path))
                && f.path == "node_modules/@openai/codex"
                && f.url.ends_with(&format!("/codex-{}.tgz", pin.codex_version))));
        }
    }

    #[test]
    fn a_codex_app_server_pin_out_of_shape_is_refused() {
        let good = Manifest::embedded();
        let pin = || good.codex_app_server.clone().unwrap();
        let mut cases: Vec<(&str, CodexAppServer)> = Vec::new();
        let mut version = pin();
        version.codex_version = "0.155".into();
        cases.push(("x.y.z", version));
        let mut bin = pin();
        bin.bin = "../codex".into();
        cases.push(("plain relative", bin));
        let mut outside = pin();
        outside.bin = "bin/codex".into();
        cases.push(("under node_modules", outside));
        let mut method = pin();
        method.delete_method = "thread/archive".into();
        cases.push(("thread/delete", method));
        let mut shape = pin();
        shape.params_shape.insert("extra".into(), "x".into());
        cases.push(("one key", shape));
        let mut no_placeholder = pin();
        no_placeholder.params_shape = BTreeMap::from([("threadId".into(), "fixed".into())]);
        cases.push(("one key", no_placeholder));
        let mut empty = pin();
        empty.initialize.client_info.name.clear();
        cases.push(("empty clientInfo", empty));
        for (want, case) in cases {
            let mut manifest = good.clone();
            manifest.codex_app_server = Some(case);
            let err = format!("{:#}", manifest.validate().unwrap_err());
            assert!(err.contains(want), "{want}: {err}");
        }
        let mut no_codex = good.clone();
        no_codex.adapters.remove("codex");
        let err = format!("{:#}", no_codex.validate().unwrap_err());
        assert!(err.contains("no codex adapter"), "{err}");
    }

    #[test]
    fn unknown_fields_are_refused() {
        let text = EMBEDDED.replacen("\"schema\": 1,", "\"schema\": 1,\n  \"extra\": true,", 1);
        assert!(Manifest::parse(&text).is_err());
    }

    fn program() -> Program {
        use base64::Engine as _;
        let file = |key: &str| ProgramFile {
            package: format!("@x/p-{key}"),
            url: format!("https://registry.npmjs.org/@x/p-{key}/-/p-{key}-1.0.0.tgz"),
            integrity: format!("sha512-{}", base64::engine::general_purpose::STANDARD.encode([7u8; 64])),
            archive_size: 10,
            unpacked_size: 20,
            compressed: "bin/p.br".into(),
            sha256: "ab".repeat(32),
            size: 30,
        };
        Program {
            package: "@x/p".into(),
            version: "1.0.0".into(),
            args: vec!["--stdio".into()],
            platforms: Platform::ALL
                .iter()
                .map(|p| (p.key().to_string(), file(p.key())))
                .collect(),
        }
    }

    #[test]
    fn a_program_is_checked_like_a_package_and_its_decompressed_digest() {
        let mut good = Manifest::embedded();
        good.programs.insert("p".into(), program());
        good.validate().unwrap();
        assert_eq!(Manifest::parse(&good.to_json()).unwrap(), good);
        type Change = Box<dyn Fn(&mut Manifest)>;
        let mut cases: Vec<(&str, Change)> = Vec::new();
        cases.push((
            "as an adapter and as a program",
            Box::new(|m| {
                let p = m.programs.remove("p").unwrap();
                m.programs.insert("codex".into(), p);
            }),
        ));
        cases.push((
            "not x.y.z",
            Box::new(|m| m.programs.get_mut("p").unwrap().version = "1.0".into()),
        ));
        cases.push((
            "no arguments",
            Box::new(|m| m.programs.get_mut("p").unwrap().args.clear()),
        ));
        cases.push((
            "lists platforms",
            Box::new(|m| {
                m.programs.get_mut("p").unwrap().platforms.remove("linux-x64");
            }),
        ));
        cases.push((
            "64 hex digits",
            Box::new(|m| {
                m.programs
                    .get_mut("p")
                    .unwrap()
                    .platforms
                    .get_mut("linux-x64")
                    .unwrap()
                    .sha256 = "ab".into()
            }),
        ));
        cases.push((
            "plain relative",
            Box::new(|m| {
                m.programs
                    .get_mut("p")
                    .unwrap()
                    .platforms
                    .get_mut("linux-x64")
                    .unwrap()
                    .compressed = "../p.br".into()
            }),
        ));
        cases.push((
            "not a plain",
            Box::new(|m| {
                m.programs
                    .get_mut("p")
                    .unwrap()
                    .platforms
                    .get_mut("linux-x64")
                    .unwrap()
                    .url = "https://elsewhere.example/p.tgz".into()
            }),
        ));
        cases.push((
            "size is zero",
            Box::new(|m| {
                m.programs
                    .get_mut("p")
                    .unwrap()
                    .platforms
                    .get_mut("linux-x64")
                    .unwrap()
                    .size = 0
            }),
        ));
        for (want, change) in cases {
            let mut manifest = good.clone();
            change(&mut manifest);
            let err = format!("{:#}", manifest.validate().unwrap_err());
            assert!(err.contains(want), "{want}: {err}");
        }
    }

    #[test]
    fn the_embedded_manifest_pins_grok_as_a_program_everywhere() {
        let manifest = Manifest::embedded();
        let grok = &manifest.programs["grok"];
        assert_eq!(grok.package, "@xai-official/grok");
        assert_eq!(grok.args, ["agent", "--no-leader", "stdio"]);
        for platform in Platform::ALL {
            let file = &grok.platforms[platform.key()];
            assert_eq!(file.package, format!("@xai-official/grok-{}", platform.key()));
            assert_eq!(file.compressed, "bin/grok.br");
            assert!(
                file.size > file.archive_size,
                "{platform:?}: the program is larger than its download"
            );
        }
    }
}
