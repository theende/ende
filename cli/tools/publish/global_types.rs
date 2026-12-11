// Copyright 2018-2026 the Deno authors. MIT license.

//! (Ende only.) Explains why the type check of the fast check output failed
//! when the public API names a type that only a global declaration provides.
//!
//! The fast check graph does not contain the `compilerOptions.types` files and
//! fast check drops `/// <reference path>`, so such a name is not found in the
//! output that JSR users type-check either.

use std::collections::HashMap;

use deno_ast::MediaType;
use deno_ast::ModuleSpecifier;
use deno_ast::ParseParams;
use deno_ast::ProgramRef;
use deno_ast::SourceTextInfo;
use deno_ast::swc::ast::Decl;
use deno_ast::swc::ast::ModuleDecl;
use deno_ast::swc::ast::ModuleItem;
use deno_ast::swc::ast::Pat;
use deno_ast::swc::ast::Stmt;
use deno_ast::swc::ast::TsModuleDecl;
use deno_ast::swc::ast::TsModuleName;
use deno_ast::swc::ast::TsNamespaceBody;
use deno_graph::ModuleGraph;
use deno_graph::ReferrerImports;
use ende_core::url::Url;

use super::diagnostics::PublishDiagnostic;
use crate::tsc::Diagnostic;
use crate::tsc::Diagnostics;

/// TS2304: Cannot find name 'X'.
const CANNOT_FIND_NAME: u64 = 2304;
/// TS2552: Cannot find name 'X'. Did you mean 'Y'?
const CANNOT_FIND_NAME_DID_YOU_MEAN: u64 = 2552;
/// TS2503: Cannot find namespace 'X'.
const CANNOT_FIND_NAMESPACE: u64 = 2503;

/// The files that may declare globals for the package: the
/// `compilerOptions.types` entries and the `/// <reference path>` and `/// <reference types>`
/// targets of the modules in the graph.
pub fn collect_candidate_files(
  graph: &ModuleGraph,
  types_imports: &[ReferrerImports],
) -> Vec<Url> {
  let mut files = Vec::new();
  for imports in types_imports {
    for import in &imports.imports {
      if let Ok(url) = imports.referrer.join(import) {
        files.push(url);
      }
    }
  }
  for module in graph.modules() {
    let Some(js) = module.js() else {
      continue;
    };
    if js.specifier.scheme() != "file" {
      continue;
    }
    for dep in js.dependencies.values() {
      if dep.imports.iter().any(|i| {
        matches!(
          i.kind,
          deno_graph::ImportKind::TsReferencePath
            | deno_graph::ImportKind::TsReferenceTypes
        )
      }) && let Some(resolved) = dep.maybe_type.ok()
      {
        files.push(resolved.specifier.clone());
      }
    }
  }
  files.retain(|f| f.scheme() == "file");
  files.sort();
  files.dedup();
  files
}

/// Maps each global name declared by the files to the first file declaring it.
/// Files that can't be read or parsed are skipped.
pub fn collect_global_names(files: &[Url]) -> HashMap<String, Url> {
  let mut names = HashMap::new();
  for file in files {
    let Ok(path) = file.to_file_path() else {
      continue;
    };
    let Ok(text) = std::fs::read_to_string(path) else {
      continue;
    };
    for name in global_names_in_text(file, text) {
      names.entry(name).or_insert_with(|| file.clone());
    }
  }
  names
}

fn global_names_in_text(specifier: &Url, text: String) -> Vec<String> {
  let Ok(parsed) = deno_ast::parse_module(ParseParams {
    specifier: specifier.clone(),
    text: text.into(),
    media_type: MediaType::from_specifier(specifier),
    capture_tokens: false,
    scope_analysis: false,
    maybe_syntax: None,
  }) else {
    return Vec::new();
  };
  let ProgramRef::Module(module) = parsed.program_ref() else {
    return Vec::new();
  };
  let is_module = module
    .body
    .iter()
    .any(|item| matches!(item, ModuleItem::ModuleDecl(_)));
  let mut names = Vec::new();
  for item in &module.body {
    match item {
      // a script's top level declarations are global
      ModuleItem::Stmt(Stmt::Decl(decl)) if !is_module => {
        collect_decl_names(decl, &mut names);
      }
      // in a module only `declare global { ... }` is
      ModuleItem::Stmt(Stmt::Decl(Decl::TsModule(m))) => {
        collect_global_block_names(m, &mut names);
      }
      ModuleItem::ModuleDecl(ModuleDecl::ExportDecl(export)) => {
        if let Decl::TsModule(m) = &export.decl {
          collect_global_block_names(m, &mut names);
        }
      }
      _ => {}
    }
  }
  names
}

fn collect_global_block_names(module: &TsModuleDecl, names: &mut Vec<String>) {
  if !module.global {
    return;
  }
  let Some(TsNamespaceBody::TsModuleBlock(block)) = &module.body else {
    return;
  };
  for item in &block.body {
    match item {
      ModuleItem::Stmt(Stmt::Decl(decl)) => collect_decl_names(decl, names),
      ModuleItem::ModuleDecl(ModuleDecl::ExportDecl(export)) => {
        collect_decl_names(&export.decl, names);
      }
      _ => {}
    }
  }
}

fn collect_decl_names(decl: &Decl, names: &mut Vec<String>) {
  match decl {
    Decl::Class(d) => names.push(d.ident.sym.to_string()),
    Decl::Fn(d) => names.push(d.ident.sym.to_string()),
    Decl::TsInterface(d) => names.push(d.id.sym.to_string()),
    Decl::TsTypeAlias(d) => names.push(d.id.sym.to_string()),
    Decl::TsEnum(d) => names.push(d.id.sym.to_string()),
    Decl::TsModule(d) => {
      if let TsModuleName::Ident(id) = &d.id
        && !d.global
      {
        names.push(id.sym.to_string());
      }
    }
    Decl::Var(d) => {
      for declarator in &d.decls {
        if let Pat::Ident(id) = &declarator.name {
          names.push(id.id.sym.to_string());
        }
      }
    }
    Decl::Using(_) => {}
  }
}

/// The name a "cannot find name" diagnostic is about. The name is the first
/// quoted text of the message in all the codes handled here.
fn missing_name(diagnostic: &Diagnostic) -> Option<&str> {
  if !matches!(
    diagnostic.code,
    CANNOT_FIND_NAME | CANNOT_FIND_NAME_DID_YOU_MEAN | CANNOT_FIND_NAMESPACE
  ) {
    return None;
  }
  let message = diagnostic.message_text.as_deref()?;
  let rest = &message[message.find('\'')? + 1..];
  Some(&rest[..rest.find('\'')?])
}

/// Returns a publish diagnostic per error when every error is a missing name
/// that one of the `globals` declares. Otherwise returns `None`.
pub fn global_type_diagnostics(
  diagnostics: &Diagnostics,
  graph: &ModuleGraph,
  globals: &HashMap<String, Url>,
) -> Option<Vec<PublishDiagnostic>> {
  if globals.is_empty() {
    return None;
  }
  let mut result = Vec::new();
  for diagnostic in diagnostics.iter() {
    let name = missing_name(diagnostic)?;
    let declared_in = globals.get(name)?;
    let specifier =
      ModuleSpecifier::parse(diagnostic.file_name.as_ref()?).ok()?;
    let module = graph.get(&specifier)?.js()?;
    let start = diagnostic
      .original_source_start
      .as_ref()
      .or(diagnostic.start.as_ref())?;
    let end = diagnostic
      .original_source_end
      .as_ref()
      .or(diagnostic.end.as_ref())
      .filter(|e| e.line == start.line && e.character > start.character)
      .map(|e| e.character)
      .unwrap_or(start.character + name.encode_utf16().count() as u64);
    result.push(PublishDiagnostic::GlobalTypeInPublicApi {
      name: name.to_string(),
      declared_in: declared_in.clone(),
      text_info: SourceTextInfo::new(module.source.text.clone()),
      referrer: deno_graph::Range {
        specifier,
        range: deno_graph::PositionRange {
          start: deno_graph::Position {
            line: start.line as usize,
            character: start.character as usize,
          },
          end: deno_graph::Position {
            line: start.line as usize,
            character: end as usize,
          },
        },
        resolution_mode: None,
      },
    });
  }
  if result.is_empty() {
    None
  } else {
    Some(result)
  }
}

#[cfg(test)]
mod tests {
  use ende_core::serde_json::json;

  use super::*;

  fn names(file: &str, text: &str) -> Vec<String> {
    let mut names =
      global_names_in_text(&Url::parse(file).unwrap(), text.into());
    names.sort();
    names
  }

  #[test]
  fn script_declarations_are_global() {
    assert_eq!(
      names(
        "file:///a/globals.d.ts",
        "interface A {}\ndeclare var b: A, c: A;\ndeclare namespace D {}\ntype E = A;",
      ),
      ["A", "D", "E", "b", "c"]
    );
  }

  #[test]
  fn module_declarations_are_global_only_in_declare_global() {
    assert_eq!(
      names(
        "file:///a/globals.d.mts",
        "interface Local {}\nexport interface Exported {}\ndeclare global {\n  interface A {}\n  var b: A;\n}\nexport {};",
      ),
      ["A", "b"]
    );
  }

  fn diagnostic(code: u64, message: &str) -> Diagnostic {
    ende_core::serde_json::from_value(json!({
      "category": 1,
      "code": code,
      "start": { "line": 0, "character": 0 },
      "end": { "line": 0, "character": 1 },
      "messageText": message,
      "fileName": "file:///a/mod.ts",
    }))
    .unwrap()
  }

  #[test]
  fn missing_name_is_read_for_the_handled_codes_only() {
    assert_eq!(
      missing_name(&diagnostic(2304, "Cannot find name 'A'.")),
      Some("A")
    );
    assert_eq!(
      missing_name(&diagnostic(
        2552,
        "Cannot find name 'A'. Did you mean 'B'?"
      )),
      Some("A")
    );
    assert_eq!(
      missing_name(&diagnostic(2503, "Cannot find namespace 'A'.")),
      Some("A")
    );
    assert_eq!(
      missing_name(&diagnostic(2322, "Type 'A' is not assignable.")),
      None
    );
  }

  #[test]
  fn unmatched_errors_are_not_explained() {
    let graph = ModuleGraph::new(deno_graph::GraphKind::All);
    let globals = HashMap::from([(
      "A".to_string(),
      Url::parse("file:///a/g.d.ts").unwrap(),
    )]);
    let diagnostics =
      Diagnostics::new(vec![diagnostic(2304, "Cannot find name 'Other'.")]);
    assert!(global_type_diagnostics(&diagnostics, &graph, &globals).is_none());
  }
}
