//! Static contract for direct destructive filesystem mutations.
//!
//! This is deliberately dependency-free and conservative: a source file that
//! contains a direct delete/Trash/rename primitive must be present in the
//! reviewed inventory. P0-B removes entries as each owner migrates to the
//! central mutation authority; new, unreviewed files fail immediately.

use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use syn::parse::Parser;
use syn::punctuated::Punctuated;
use syn::visit::{self, Visit};
use syn::{Attribute, Item, Meta, Token, UseTree};

#[derive(Debug, Deserialize)]
struct Inventory {
    patterns: Vec<String>,
    entries: Vec<Entry>,
}

#[derive(Debug, Deserialize)]
struct Entry {
    path: String,
    allowed_patterns: BTreeSet<String>,
}

fn rust_files_under(root: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            rust_files_under(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

fn contains_direct_destructive_mutation(source: &str, patterns: &[String]) -> bool {
    !detected_direct_destructive_patterns(source, patterns).is_empty()
}

fn detected_direct_destructive_patterns(source: &str, patterns: &[String]) -> BTreeSet<String> {
    let file = syn::parse_file(source).expect("parse Rust source for mutation inventory");
    if attributes_require_test(&file.attrs) {
        return BTreeSet::new();
    }

    let mut imports = ImportedNames::default();
    imports.visit_file(&file);
    let mut visitor = MutationPathVisitor {
        patterns,
        detected: BTreeSet::new(),
        imports,
    };
    visitor.visit_file(&file);
    visitor.detected
}

struct MutationPathVisitor<'a> {
    patterns: &'a [String],
    detected: BTreeSet<String>,
    imports: ImportedNames,
}

impl MutationPathVisitor<'_> {
    fn record_path<'a>(&mut self, segments: impl Iterator<Item = &'a str>) {
        let segments: Vec<_> = segments.map(str::to_string).collect();
        let mut candidates = BTreeSet::from([segments.clone()]);
        if let Some(imports) = segments
            .first()
            .and_then(|local_name| self.imports.aliases.get(local_name))
        {
            for imported in imports {
                let mut resolved = imported.clone();
                resolved.extend_from_slice(&segments[1..]);
                candidates.insert(resolved);
            }
        }
        for prefix in &self.imports.glob_prefixes {
            let mut resolved = prefix.clone();
            resolved.extend_from_slice(&segments);
            candidates.insert(resolved);
        }

        let mut matched = false;
        for candidate in candidates {
            matched |= self.record_resolved_path(&candidate.join("::"));
        }
        if !matched && !self.imports.glob_prefixes.is_empty() && segments.len() == 1 {
            for pattern in self.patterns {
                if pattern.rsplit("::").next() == segments.first().map(String::as_str) {
                    self.detected.insert(pattern.clone());
                }
            }
        }
    }

    fn record_resolved_path(&mut self, path: &str) -> bool {
        if let Some(pattern) = self
            .patterns
            .iter()
            .filter(|pattern| path == **pattern || path.ends_with(&format!("::{pattern}")))
            .max_by_key(|pattern| pattern.len())
        {
            self.detected.insert(pattern.clone());
            true
        } else {
            false
        }
    }

    fn record_macro_tokens(&mut self, stream: proc_macro2::TokenStream) {
        let tokens: Vec<_> = stream.into_iter().collect();
        let mut index = 0;
        while index < tokens.len() {
            if let proc_macro2::TokenTree::Group(group) = &tokens[index] {
                self.record_macro_tokens(group.stream());
            }
            let proc_macro2::TokenTree::Ident(first) = &tokens[index] else {
                index += 1;
                continue;
            };

            let mut segments = vec![first.to_string()];
            let mut cursor = index + 1;
            while cursor + 2 < tokens.len()
                && matches!(&tokens[cursor], proc_macro2::TokenTree::Punct(colon) if colon.as_char() == ':')
                && matches!(&tokens[cursor + 1], proc_macro2::TokenTree::Punct(colon) if colon.as_char() == ':')
            {
                let proc_macro2::TokenTree::Ident(segment) = &tokens[cursor + 2] else {
                    break;
                };
                segments.push(segment.to_string());
                cursor += 3;
            }
            self.record_path(segments.iter().map(String::as_str));
            index = cursor;
        }
    }
}

#[derive(Default)]
struct ImportedNames {
    aliases: BTreeMap<String, BTreeSet<Vec<String>>>,
    glob_prefixes: BTreeSet<Vec<String>>,
}

impl ImportedNames {
    fn collect_use_tree(&mut self, tree: &UseTree, prefix: &[String]) {
        match tree {
            UseTree::Path(path) => {
                let mut nested_prefix = prefix.to_vec();
                nested_prefix.push(path.ident.to_string());
                self.collect_use_tree(&path.tree, &nested_prefix);
            }
            UseTree::Name(name) => {
                let mut imported = prefix.to_vec();
                let local_name = if name.ident == "self" {
                    let Some(local_name) = imported.last().cloned() else {
                        return;
                    };
                    local_name
                } else {
                    imported.push(name.ident.to_string());
                    name.ident.to_string()
                };
                self.aliases.entry(local_name).or_default().insert(imported);
            }
            UseTree::Rename(rename) => {
                if rename.rename == "_" {
                    return;
                }
                let mut imported = prefix.to_vec();
                if rename.ident != "self" {
                    imported.push(rename.ident.to_string());
                }
                self.aliases
                    .entry(rename.rename.to_string())
                    .or_default()
                    .insert(imported);
            }
            UseTree::Glob(_) => {
                self.glob_prefixes.insert(prefix.to_vec());
            }
            UseTree::Group(group) => {
                for item in &group.items {
                    self.collect_use_tree(item, prefix);
                }
            }
        }
    }
}

impl<'ast> Visit<'ast> for ImportedNames {
    fn visit_item(&mut self, item: &'ast Item) {
        if item_attributes(item).is_some_and(attributes_require_test) {
            return;
        }
        if let Item::Use(import) = item {
            self.collect_use_tree(&import.tree, &[]);
            return;
        }
        visit::visit_item(self, item);
    }
}

impl<'ast> Visit<'ast> for MutationPathVisitor<'_> {
    fn visit_item(&mut self, item: &'ast Item) {
        if item_attributes(item).is_some_and(attributes_require_test) {
            return;
        }
        if let Item::Verbatim(tokens) = item {
            self.record_macro_tokens(tokens.clone());
            return;
        }
        visit::visit_item(self, item);
    }

    fn visit_expr_path(&mut self, expression: &'ast syn::ExprPath) {
        self.record_path(
            expression
                .path
                .segments
                .iter()
                .map(|segment| segment.ident.to_string())
                .collect::<Vec<_>>()
                .iter()
                .map(String::as_str),
        );
        visit::visit_expr_path(self, expression);
    }

    fn visit_macro(&mut self, invocation: &'ast syn::Macro) {
        self.record_macro_tokens(invocation.tokens.clone());
    }
}

fn item_attributes(item: &Item) -> Option<&[Attribute]> {
    match item {
        Item::Const(item) => Some(&item.attrs),
        Item::Enum(item) => Some(&item.attrs),
        Item::ExternCrate(item) => Some(&item.attrs),
        Item::Fn(item) => Some(&item.attrs),
        Item::ForeignMod(item) => Some(&item.attrs),
        Item::Impl(item) => Some(&item.attrs),
        Item::Macro(item) => Some(&item.attrs),
        Item::Mod(item) => Some(&item.attrs),
        Item::Static(item) => Some(&item.attrs),
        Item::Struct(item) => Some(&item.attrs),
        Item::Trait(item) => Some(&item.attrs),
        Item::TraitAlias(item) => Some(&item.attrs),
        Item::Type(item) => Some(&item.attrs),
        Item::Union(item) => Some(&item.attrs),
        Item::Use(item) => Some(&item.attrs),
        Item::Verbatim(_) => None,
        _ => None,
    }
}

fn attributes_require_test(attributes: &[Attribute]) -> bool {
    attributes.iter().any(|attribute| {
        if !attribute.path().is_ident("cfg") {
            return false;
        }
        let Meta::List(cfg) = &attribute.meta else {
            return false;
        };
        Punctuated::<Meta, Token![,]>::parse_terminated
            .parse2(cfg.tokens.clone())
            .is_ok_and(|predicates| {
                !predicates.is_empty() && predicates.iter().all(cfg_predicate_requires_test)
            })
    })
}

fn cfg_predicate_requires_test(predicate: &Meta) -> bool {
    match predicate {
        Meta::Path(path) => path.is_ident("test"),
        Meta::List(list) if list.path.is_ident("all") => {
            Punctuated::<Meta, Token![,]>::parse_terminated
                .parse2(list.tokens.clone())
                .is_ok_and(|predicates| predicates.iter().any(cfg_predicate_requires_test))
        }
        Meta::List(list) if list.path.is_ident("any") => {
            Punctuated::<Meta, Token![,]>::parse_terminated
                .parse2(list.tokens.clone())
                .is_ok_and(|predicates| {
                    !predicates.is_empty() && predicates.iter().all(cfg_predicate_requires_test)
                })
        }
        Meta::List(_) | Meta::NameValue(_) => false,
    }
}

fn source_matches_allowed_patterns(
    source: &str,
    patterns: &[String],
    allowed_patterns: &BTreeSet<String>,
) -> bool {
    detected_direct_destructive_patterns(source, patterns) == *allowed_patterns
}

#[test]
fn inline_test_scope_does_not_hide_later_production_mutations() {
    let patterns = vec!["std::fs::rename".to_string()];
    let source = r#"
#[cfg(test)]
fn test_only_helper() {
    std::fs::rename("fixture", "moved-fixture").unwrap();
}

fn production_quarantine_move() {
    std::fs::rename("threat", "quarantine").unwrap();
}
"#;

    assert!(contains_direct_destructive_mutation(source, &patterns));
}

#[test]
fn whole_file_test_cfg_excludes_fixture_mutations() {
    let patterns = vec!["std::fs::remove_file".to_string()];
    let source = r#"
#![cfg(all(test, target_os = "macos"))]

fn destructive_fixture() {
    std::fs::remove_file("owned-fixture").unwrap();
}
"#;

    assert!(!contains_direct_destructive_mutation(source, &patterns));
}

#[test]
fn nested_inner_test_cfg_does_not_hide_later_production_mutations() {
    let patterns = vec!["std::fs::rename".to_string()];
    let source = r#"
mod fixture_support {
    #![cfg(test)]

    fn destructive_fixture() {
        std::fs::rename("fixture", "moved-fixture").unwrap();
    }
}

fn production_quarantine_move() {
    std::fs::rename("threat", "quarantine").unwrap();
}
"#;

    assert!(contains_direct_destructive_mutation(source, &patterns));
}

#[test]
fn braces_in_test_literals_do_not_hide_later_production_mutations() {
    let patterns = vec!["std::fs::rename".to_string()];
    let source = r#"
#[cfg(test)]
mod fixture_support {
    const UNBALANCED_LITERAL: &str = "{";
}

fn production_quarantine_move() {
    std::fs::rename("threat", "quarantine").unwrap();
}
"#;

    assert!(contains_direct_destructive_mutation(source, &patterns));
}

#[test]
fn approved_executor_rejects_an_unlisted_destructive_primitive() {
    let patterns = vec!["remove_file".to_string(), "renameat2".to_string()];
    let allowed_patterns = BTreeSet::from(["renameat2".to_string()]);
    let source = r#"
fn quarantine_no_replace() {
    libc::renameat2(0, std::ptr::null(), 0, std::ptr::null(), 0);
}

fn unreviewed_delete() {
    std::fs::remove_file("threat").unwrap();
}
"#;

    assert!(!source_matches_allowed_patterns(
        source,
        &patterns,
        &allowed_patterns
    ));
}

#[test]
fn imported_alias_does_not_hide_an_unapproved_destructive_call() {
    let patterns = vec!["remove_dir_all".to_string()];
    let source = r#"
use std::fs::remove_dir_all as purge;

fn unreviewed_delete(path: &std::path::Path) {
    purge(path).unwrap();
}
"#;

    assert!(!source_matches_allowed_patterns(
        source,
        &patterns,
        &BTreeSet::new()
    ));
}

#[test]
fn glob_import_does_not_hide_an_unapproved_destructive_call() {
    let patterns = vec!["std::fs::rename".to_string()];
    let source = r#"
use std::fs::*;

fn unreviewed_move(source: &std::path::Path, destination: &std::path::Path) {
    rename(source, destination).unwrap();
}
"#;

    assert!(!source_matches_allowed_patterns(
        source,
        &patterns,
        &BTreeSet::new()
    ));
}

fn assert_import_shadow_does_not_hide_literal_trash_call(source: &str) {
    assert!(!source_matches_allowed_patterns(
        source,
        &["trash::delete".to_string()],
        &BTreeSet::new()
    ));
}

#[test]
fn nested_alias_does_not_hide_an_outer_literal_destructive_call() {
    let source = r#"
fn unreviewed_delete(path: &std::path::Path) {
    trash::delete(path).unwrap();
}

fn helper(path: &std::path::Path) {
    use crate::shim as trash;
    trash::delete(path).unwrap();
}
"#;

    assert_import_shadow_does_not_hide_literal_trash_call(source);
}

#[test]
fn sibling_alias_does_not_hide_a_literal_destructive_call() {
    let source = r#"
mod destructive_owner {
    fn unreviewed_delete(path: &std::path::Path) {
        trash::delete(path).unwrap();
    }
}

mod unrelated_helper {
    use crate::shim as trash;

    fn helper(path: &std::path::Path) {
        trash::delete(path).unwrap();
    }
}
"#;

    assert_import_shadow_does_not_hide_literal_trash_call(source);
}

#[test]
fn grouped_alias_does_not_hide_a_literal_destructive_call() {
    let source = r#"
use crate::{other, shim as trash};

fn helper(path: &std::path::Path) {
    trash::delete(path).unwrap();
}

fn unreviewed_delete(path: &std::path::Path) {
    ::trash::delete(path).unwrap();
}
"#;

    assert_import_shadow_does_not_hide_literal_trash_call(source);
}

#[test]
fn self_rename_does_not_hide_a_literal_destructive_call() {
    let source = r#"
use crate::shim::{self as trash};

fn helper(path: &std::path::Path) {
    trash::delete(path).unwrap();
}

fn unreviewed_delete(path: &std::path::Path) {
    ::trash::delete(path).unwrap();
}
"#;

    assert_import_shadow_does_not_hide_literal_trash_call(source);
}

#[test]
fn every_direct_destructive_mutation_owner_is_in_the_reviewed_inventory() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let inventory_path = root.join("verification/mutation_inventory.json");
    let inventory: Inventory = serde_json::from_str(
        &fs::read_to_string(&inventory_path).expect("read mutation inventory"),
    )
    .expect("parse mutation inventory");

    let reviewed: BTreeMap<String, BTreeSet<String>> = inventory
        .entries
        .into_iter()
        .map(|entry| (entry.path, entry.allowed_patterns))
        .collect();

    let mut files = Vec::new();
    rust_files_under(&root.join("src"), &mut files);

    let actual: BTreeMap<String, BTreeSet<String>> = files
        .into_iter()
        .filter_map(|path| {
            let source = fs::read_to_string(&path).expect("read Rust source");
            let detected = detected_direct_destructive_patterns(&source, &inventory.patterns);
            if detected.is_empty() {
                return None;
            }
            let relative = path
                .strip_prefix(root)
                .expect("source under repository root")
                .to_string_lossy()
                .to_string();
            Some((relative, detected))
        })
        .collect();

    assert_eq!(
        actual, reviewed,
        "direct destructive mutation surface or per-file primitive set changed; review the call, then migrate it or update verification/mutation_inventory.json"
    );
}
