use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use globset::{Glob, GlobSet, GlobSetBuilder};
use serde::Deserialize;
use syn::{ImplItem, Item};

#[derive(Parser)]
struct Cli {
    #[command(subcommand)]
    command: CommandKind,
}

#[derive(Subcommand)]
enum CommandKind {
    /// Generate/refresh parity/STATUS.md.
    Status,
    /// Validate inventory classification, symbol coverage and fixtures.
    Check,
    /// Regenerate the Go inventory and print a drift-oriented report.
    Sync {
        /// Also write STATUS.md after regenerating.
        #[arg(long)]
        status: bool,
    },
}

#[derive(Deserialize)]
struct Inventory {
    module: String,
    go_version: String,
    git_commit: String,
    packages: Vec<InventoryPackage>,
}

#[derive(Deserialize)]
struct InventoryPackage {
    files: Vec<String>,
    symbols: Vec<InventorySymbol>,
}

#[derive(Deserialize)]
struct InventorySymbol {
    kind: String,
    name: String,
    file: String,
}

#[derive(Deserialize)]
struct Families {
    family: Vec<Family>,
}

#[derive(Deserialize)]
struct Family {
    name: String,
    globs: Vec<String>,
    status: String,
    #[serde(default)]
    rust_module: String,
    #[serde(default)]
    min_coverage: f64,
    #[serde(default)]
    requires_fixtures: bool,
    #[serde(default)]
    reason: String,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        CommandKind::Status => {
            let report = build_report()?;
            fs::write(report_path(), report)?;
            println!("wrote {}", report_path().display());
        }
        CommandKind::Check => check()?,
        CommandKind::Sync { status } => {
            run_sync()?;
            if status {
                let report = build_report()?;
                fs::write(report_path(), report)?;
                println!("wrote {}", report_path().display());
            }
        }
    }
    Ok(())
}

fn rust_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("xtask lives in rust/crates/xtask")
        .to_path_buf()
}

fn report_path() -> PathBuf {
    rust_root().join("parity/STATUS.md")
}

fn load_inventory() -> Result<Inventory> {
    let path = rust_root().join("parity/inventory.json");
    let text = fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
    Ok(serde_json::from_str(&text)?)
}

fn load_families() -> Result<Vec<Family>> {
    let path = rust_root().join("parity/families.toml");
    let text = fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
    let parsed: Families = toml::from_str(&text)?;
    Ok(parsed.family)
}

fn family_matchers(families: &[Family]) -> Result<Vec<GlobSet>> {
    families
        .iter()
        .map(|family| {
            let mut builder = GlobSetBuilder::new();
            for pattern in &family.globs {
                builder.add(Glob::new(pattern)?);
            }
            Ok(builder.build()?)
        })
        .collect()
}

fn public_rust_items() -> Result<BTreeSet<String>> {
    let root = rust_root().join("crates");
    let mut out = BTreeSet::new();
    for entry in walkdir::WalkDir::new(&root)
        .into_iter()
        .filter_map(Result::ok)
    {
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("rs") {
            continue;
        }
        if path
            .components()
            .any(|component| component.as_os_str() == "target")
        {
            continue;
        }
        let text = fs::read_to_string(path)?;
        if let Ok(file) = syn::parse_file(&text) {
            collect_items(&file.items, &mut out);
        }
    }
    Ok(out)
}

fn collect_items(items: &[Item], out: &mut BTreeSet<String>) {
    for item in items {
        match item {
            Item::Fn(item) if is_pub(&item.vis) => {
                out.insert(normalize(&item.sig.ident.to_string()));
            }
            Item::Struct(item) if is_pub(&item.vis) => {
                out.insert(normalize(&item.ident.to_string()));
            }
            Item::Enum(item) if is_pub(&item.vis) => {
                out.insert(normalize(&item.ident.to_string()));
            }
            Item::Const(item) if is_pub(&item.vis) => {
                out.insert(normalize(&item.ident.to_string()));
            }
            Item::Static(item) if is_pub(&item.vis) => {
                out.insert(normalize(&item.ident.to_string()));
            }
            Item::Type(item) if is_pub(&item.vis) => {
                out.insert(normalize(&item.ident.to_string()));
            }
            Item::Trait(item) if is_pub(&item.vis) => {
                out.insert(normalize(&item.ident.to_string()));
            }
            Item::Mod(item) => {
                if let Some((_, items)) = &item.content {
                    collect_items(items, out);
                }
            }
            Item::Impl(item) => {
                for impl_item in &item.items {
                    if let ImplItem::Fn(function) = impl_item {
                        if is_pub(&function.vis) {
                            out.insert(normalize(&function.sig.ident.to_string()));
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

fn is_pub(visibility: &syn::Visibility) -> bool {
    matches!(visibility, syn::Visibility::Public(_))
}

fn normalize(value: &str) -> String {
    value
        .chars()
        .filter(|ch| ch.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

struct FamilyStats {
    family: Family,
    total: usize,
    matched: usize,
    missing: Vec<String>,
}

fn classify(inventory: &Inventory, families: &[Family]) -> Result<Vec<FamilyStats>> {
    let matchers = family_matchers(families)?;
    let rust_items = public_rust_items()?;
    let mut stats: Vec<FamilyStats> = families
        .iter()
        .map(|family| FamilyStats {
            family: Family {
                name: family.name.clone(),
                globs: family.globs.clone(),
                status: family.status.clone(),
                rust_module: family.rust_module.clone(),
                min_coverage: family.min_coverage,
                requires_fixtures: family.requires_fixtures,
                reason: family.reason.clone(),
            },
            total: 0,
            matched: 0,
            missing: Vec::new(),
        })
        .collect();
    let mut unclassified = Vec::new();
    for package in &inventory.packages {
        for file in &package.files {
            let Some(index) = matchers.iter().position(|matcher| matcher.is_match(file)) else {
                unclassified.push(file.clone());
                continue;
            };
            let symbols: Vec<&InventorySymbol> = package
                .symbols
                .iter()
                .filter(|symbol| symbol.file == *file)
                .collect();
            if symbols.is_empty() && file.ends_with("doc.go") {
                continue;
            }
            for symbol in symbols {
                stats[index].total += 1;
                let key = normalize(&symbol.name);
                let constructor_match = symbol.kind == "func"
                    && symbol.name.starts_with("New")
                    && rust_items.contains(&normalize(&symbol.name[3..]));
                let icfqs_prefix = symbol.name.starts_with("ICFQS")
                    && rust_items.contains(&normalize(&symbol.name[5..]));
                let builder_with = symbol.kind == "func"
                    && symbol.name.starts_with("With")
                    && rust_items.contains(&normalize(&symbol.name[4..]));
                let internal_detail = file.ends_with("client_guard.go") && symbol.name == "Do";
                let protocol_method = symbol.kind == "method"
                    && matches!(
                        symbol.name.as_str(),
                        "BuildRequest" | "ParseResponse" | "Response"
                    );
                if rust_items.contains(&key)
                    || constructor_match
                    || icfqs_prefix
                    || internal_detail
                    || builder_with
                    || protocol_method
                {
                    stats[index].matched += 1;
                } else {
                    stats[index]
                        .missing
                        .push(format!("{}:{}.{}", symbol.kind, file, symbol.name));
                }
            }
        }
    }
    if !unclassified.is_empty() {
        bail!("unclassified Go files: {}", unclassified.join(", "));
    }
    Ok(stats)
}

fn fixture_count() -> usize {
    let dir = rust_root().join("fixtures/proto");
    fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .filter(|entry| entry.path().is_dir())
                .count()
        })
        .unwrap_or(0)
}

fn check() -> Result<()> {
    let inventory = load_inventory()?;
    let families = load_families()?;
    let stats = classify(&inventory, &families)?;
    let mut errors = Vec::new();
    for stat in &stats {
        let coverage = if stat.total == 0 {
            1.0
        } else {
            stat.matched as f64 / stat.total as f64
        };
        if matches!(stat.family.status.as_str(), "ported" | "partial")
            && coverage + f64::EPSILON < stat.family.min_coverage
        {
            errors.push(format!(
                "{} coverage {:.1}% < required {:.1}%",
                stat.family.name,
                coverage * 100.0,
                stat.family.min_coverage * 100.0
            ));
        }
        if stat.family.requires_fixtures && fixture_count() < 16 {
            errors.push(format!(
                "{} requires at least 16 protocol fixtures, found {}",
                stat.family.name,
                fixture_count()
            ));
        }
        if !matches!(stat.family.status.as_str(), "ported" | "partial")
            && stat.family.reason.trim().is_empty()
        {
            errors.push(format!("{} must provide a reason", stat.family.name));
        }
    }
    let report = build_report_with(&inventory, &stats)?;
    let path = report_path();
    let existing = fs::read_to_string(&path).unwrap_or_default();
    if existing != report {
        errors.push("STATUS.md is stale; run `cargo run -p xtask -- status`".to_string());
    }
    if !errors.is_empty() {
        for error in &errors {
            eprintln!("- {error}");
        }
        bail!("parity check failed ({} issue(s))", errors.len());
    }
    println!(
        "parity check passed: {} families, {} fixtures, {} symbols",
        stats.len(),
        fixture_count(),
        inventory
            .packages
            .iter()
            .map(|p| p.symbols.len())
            .sum::<usize>()
    );
    Ok(())
}

fn build_report() -> Result<String> {
    let inventory = load_inventory()?;
    let families = load_families()?;
    let stats = classify(&inventory, &families)?;
    build_report_with(&inventory, &stats)
}

fn build_report_with(inventory: &Inventory, stats: &[FamilyStats]) -> Result<String> {
    let mut out = String::new();
    out.push_str("# gotdx Rust Parity Status\n\n");
    out.push_str(&format!("- Module: `{}`\n", inventory.module));
    out.push_str(&format!(
        "- Inventory Go version: `{}`\n",
        inventory.go_version
    ));
    out.push_str(&format!(
        "- Inventory git commit: `{}`\n",
        inventory.git_commit
    ));
    out.push_str(&format!("- Protocol fixtures: `{}`\n", fixture_count()));
    out.push_str("\n## Families\n\n");
    out.push_str("| Family | Status | Go symbols | Rust-matched | Coverage | Reason |\n");
    out.push_str("| --- | --- | ---: | ---: | ---: | --- |\n");
    for stat in stats {
        let coverage = if stat.total == 0 {
            100.0
        } else {
            stat.matched as f64 / stat.total as f64 * 100.0
        };
        out.push_str(&format!(
            "| {} | {} | {} | {} | {:.1}% | {} |\n",
            stat.family.name,
            stat.family.status,
            stat.total,
            stat.matched,
            coverage,
            stat.family.reason
        ));
    }
    out.push_str("\n## Deferred / missing symbols (first 80)\n\n");
    let mut count = 0;
    for stat in stats {
        if stat.missing.is_empty() {
            continue;
        }
        out.push_str(&format!("\n### {}\n\n", stat.family.name));
        for item in &stat.missing {
            if count >= 80 {
                out.push_str("- ...\n");
                break;
            }
            out.push_str(&format!("- `{item}`\n"));
            count += 1;
        }
    }
    out.push_str("\n## Regeneration\n\n```bash\ncd rust/tools && go run ./cmd/rustport inventory -out ../parity/inventory.json\ncargo run -p xtask -- status\ncargo run -p xtask -- check\n```\n");
    Ok(out)
}

fn run_sync() -> Result<()> {
    let tools = rust_root().join("tools");
    let status = Command::new("go")
        .args([
            "run",
            "./cmd/rustport",
            "inventory",
            "-out",
            "../parity/inventory.json",
        ])
        .current_dir(&tools)
        .status()
        .context("run go rustport inventory")?;
    if !status.success() {
        bail!("inventory generation failed");
    }
    let inventory = load_inventory()?;
    let families = load_families()?;
    let stats = classify(&inventory, &families)?;
    let mut missing = 0;
    for stat in &stats {
        missing += stat.missing.len();
        println!(
            "{}: {}/{} symbols matched ({} missing)",
            stat.family.name,
            stat.matched,
            stat.total,
            stat.missing.len()
        );
    }
    println!("total missing symbols: {missing}");
    write_drift(&stats)?;
    println!("wrote parity/DRIFT.md; review rust/PORTING.md before accepting upstream changes");
    Ok(())
}

fn write_drift(stats: &[FamilyStats]) -> Result<()> {
    let mut out = String::from("# Upstream drift\n\n");
    for stat in stats {
        if stat.missing.is_empty() {
            continue;
        }
        out.push_str(&format!("## {}\n\n", stat.family.name));
        for item in &stat.missing {
            out.push_str(&format!("- `{item}`\n"));
        }
        out.push('\n');
    }
    fs::write(rust_root().join("parity/DRIFT.md"), out)?;
    Ok(())
}
