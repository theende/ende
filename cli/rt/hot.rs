// Copyright 2026 the Ende authors. MIT license.

//! New code for the embedded modules of an app that `ende desktop --hmr` runs.
//! There is no module graph, lockfile or type checker here, so whatever only a
//! build can tell is a reason to rebuild instead. (Ende only.)

use std::collections::HashMap;
use std::collections::HashSet;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;

use deno_ast::swc::ast;
use deno_ast::swc::ecma_visit::Visit;
use deno_ast::swc::ecma_visit::VisitWith;
use deno_ast::swc::ecma_visit::noop_visit_type;
use deno_error::JsErrorBox;
use deno_media_type::MediaType;
use ende_core::ModuleSource;
use ende_core::ModuleSourceCode;
use ende_core::ModuleType;
use ende_core::url::Url;
use ende_resolver::emit::invalid_syntax_parse_diagnostics;
use ende_resolver::emit::transpile_for_ende_compile;
use ende_resolver::ende_json::TranspileAndEmitOptions;
use ende_resolver::ende_json::transpile_options_from_ende_json;
use tokio::sync::mpsc;

use crate::binary::EndeCompileModuleData;
use crate::binary::nearest_config;
use crate::hmr::HmrEvent;
use crate::run::SharedModuleLoaderState;

/// What the module loaders share with the [`crate::hmr::DesktopHmrRunner`].
pub(crate) struct HotModules {
  /// By their path in the VFS.
  replaced: Mutex<HashMap<PathBuf, HotModule>>,
  pub(crate) event_tx: mpsc::UnboundedSender<HmrEvent>,
}

/// The new code of a module.
#[derive(Clone)]
pub(crate) struct HotModule {
  pub(crate) source: Arc<str>,
  /// What to run, or the error in `source`.
  pub(crate) code: Result<HotCode, String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HotCode {
  pub(crate) text: Arc<str>,
  /// Unless `text` is the source.
  pub(crate) source_map: Option<Arc<[u8]>>,
}

/// What [`HotModules::replace`] replaced.
pub(crate) struct UndoReplace(Vec<(PathBuf, Option<HotModule>)>);

impl HotModules {
  pub(crate) fn new(event_tx: mpsc::UnboundedSender<HmrEvent>) -> Self {
    Self {
      replaced: Default::default(),
      event_tx,
    }
  }

  pub(crate) fn get(&self, specifier: &Url) -> Option<HotModule> {
    if specifier.scheme() != "file" {
      return None;
    }
    let path = deno_path_util::url_to_file_path(specifier).ok()?;
    self.replaced.lock().unwrap().get(&path).cloned()
  }

  /// Makes the loader of the main thread return new code.
  pub(crate) fn replace(
    &self,
    modules: impl IntoIterator<Item = (Url, HotModule)>,
  ) -> UndoReplace {
    let mut replaced = self.replaced.lock().unwrap();
    UndoReplace(
      modules
        .into_iter()
        .filter_map(|(specifier, module)| {
          let path = deno_path_util::url_to_file_path(&specifier).ok()?;
          let before = replaced.insert(path.clone(), module);
          Some((path, before))
        })
        .collect(),
    )
  }

  /// Brings the code back that still runs, and its source map with it.
  pub(crate) fn undo(&self, undo: UndoReplace) {
    let mut replaced = self.replaced.lock().unwrap();
    // In reverse, because a module can be there twice.
    for (path, before) in undo.0.into_iter().rev() {
      match before {
        Some(module) => replaced.insert(path, module),
        None => replaced.remove(&path),
      };
    }
  }
}

impl HotModule {
  pub(crate) fn load(
    self,
    specifier: &Url,
  ) -> Result<ModuleSource, JsErrorBox> {
    let code = self.code.map_err(JsErrorBox::type_error)?;
    Ok(ModuleSource::new(
      ModuleType::JavaScript,
      ModuleSourceCode::String(code.text.into()),
      specifier,
      // The cache is for the embedded code.
      None,
    ))
  }

  pub(crate) fn source_map(&self) -> Option<Vec<u8>> {
    Some(self.code.as_ref().ok()?.source_map.as_ref()?.to_vec())
  }
}

/// Whether the modules of this type are JavaScript, maybe after transpiling.
pub(crate) fn is_code(media_type: MediaType) -> bool {
  matches!(
    media_type,
    MediaType::JavaScript | MediaType::Mjs | MediaType::Cjs
  ) || media_type.is_emittable()
}

/// The embedded modules, and the files they were built from.
pub(crate) struct EmbeddedModules {
  pub(crate) shared: Arc<SharedModuleLoaderState>,
  /// See [`crate::hmr::HmrOptions::source_root`].
  pub(crate) source_root: PathBuf,
}

impl EmbeddedModules {
  /// The file an embedded one was made from. `None` for a path outside of the
  /// VFS.
  pub(crate) fn path_on_disk(&self, vfs_path: &Path) -> Option<PathBuf> {
    let relative = vfs_path.strip_prefix(self.shared.vfs.root()).ok()?;
    Some(self.source_root.join(relative))
  }

  /// `message` with the URLs of embedded modules replaced by the ones of the
  /// files that the user edits.
  pub(crate) fn name_on_disk(&self, message: &str) -> String {
    let url = deno_path_util::url_from_directory_path;
    match (url(self.shared.vfs.root()), url(&self.source_root)) {
      (Ok(root), Ok(source_root)) => {
        message.replace(root.as_str(), source_root.as_str())
      }
      _ => message.to_string(),
    }
  }

  fn file_on_disk(&self, specifier: &Url) -> Option<PathBuf> {
    self.path_on_disk(&deno_path_util::url_to_file_path(specifier).ok()?)
  }

  /// What the build embedded for `specifier`, never what's on disk.
  fn read<'a>(
    &'a self,
    specifier: &'a Url,
  ) -> Option<EndeCompileModuleData<'a>> {
    let not_found = |_: &Path| Err(std::io::ErrorKind::NotFound.into());
    let modules = &self.shared.modules;
    modules.read_or_else(specifier, not_found).ok().flatten()
  }

  /// The new code of the embedded module `specifier`, or why only a build can
  /// make it.
  pub(crate) fn new_code(
    &self,
    specifier: &Url,
    source: &[u8],
  ) -> Result<HotModule, String> {
    let rebuild = |reason: &str| format!("{specifier} {reason}");
    let decode = |bytes: &[u8]| -> Result<Arc<str>, String> {
      let text = std::str::from_utf8(bytes)
        .map_err(|_| rebuild("changed and isn't UTF-8"))?;
      Ok(text.strip_prefix('\u{FEFF}').unwrap_or(text).into())
    };
    let path = self
      .file_on_disk(specifier)
      .ok_or_else(|| rebuild("isn't embedded"))?;
    let embedded = self
      .read(specifier)
      .ok_or_else(|| rebuild("isn't embedded"))?;
    // As the build does it, which can put the name of the file in the code.
    let url = deno_path_util::url_from_file_path(&path)
      .map_err(|err| err.to_string())?;
    let media_type = embedded.media_type;
    let options = options_on_disk(&path).map_err(|err| {
      rebuild(&format!(
        "changed, and its compiler options are invalid: {err}"
      ))
    })?;
    if media_type.is_emittable() {
      // Flags, a workspace or a later edit of the config file can make the
      // options differ from the ones of the build.
      let original = decode(&embedded.data)?;
      let expected = embedded.transpiled.as_ref().unwrap_or(&embedded.data);
      let is_same = emit(&url, media_type, original, &options)
        .is_ok_and(|code| code.text.as_bytes() == expected.as_ref());
      if !is_same {
        return Err(rebuild(
          "changed, and only a build knows its compiler options",
        ));
      }
    }
    let source = decode(source)?;
    let code = emit(&url, media_type, source.clone(), &options);
    Ok(HotModule { source, code })
  }

  /// Fails if one of `modules` imports something that isn't there yet, for
  /// which the build has checks: permissions, the lockfile and so on. `loaded`
  /// are the modules that the app runs.
  pub(crate) fn check_imports(
    &self,
    modules: &[(Url, HotModule)],
    loaded: &HashSet<Url>,
  ) -> Result<(), String> {
    let mut seen: HashSet<Url> = modules
      .iter()
      .map(|(specifier, _)| specifier.clone())
      .collect();
    let mut left = vec![];
    for (specifier, module) in modules {
      if let Ok(code) = &module.code {
        let imports = imports(&code.text);
        left.extend(imports.all().map(|i| (specifier.clone(), i.clone())));
      }
    }
    while let Some((referrer, import)) = left.pop() {
      let specifier = self
        .shared
        .resolve(&import, &referrer)
        .map_err(|err| format!("{referrer} imports \"{import}\": {err}"))?;
      if loaded.contains(&specifier) || !seen.insert(specifier.clone()) {
        continue;
      }
      let rebuild =
        |reason| format!("{referrer} imports {specifier}, which {reason}");
      let module = self
        .read(&specifier)
        .ok_or_else(|| rebuild("the app doesn't have yet"))?;
      if let Some(path) = self.file_on_disk(&specifier)
        && !std::fs::read(path).is_ok_and(|source| source == *module.data)
      {
        return Err(rebuild("changed since the build"));
      }
      if module.media_type.is_emittable() && module.transpiled.is_none() {
        // Included as a file (`--include`), so the build didn't see its code.
        return Err(rebuild("the build didn't transpile"));
      }
      if is_code(module.media_type) {
        let code = module.transpiled.as_ref().unwrap_or(&module.data);
        // What it imports with `import()` may be missing on purpose.
        let imports = imports(&String::from_utf8_lossy(code));
        let found = module.specifier;
        left.extend(imports.fixed.into_iter().map(|i| (found.clone(), i)));
      }
    }
    Ok(())
  }
}

/// The compiler options that apply to the file at `path`. Not the ones of
/// `transpile_runtime_module`, which looks above the path in the VFS, and only
/// for the first module.
fn options_on_disk(path: &Path) -> Result<TranspileAndEmitOptions, String> {
  let compiler_options = nearest_config(path)
    .and_then(|config| config.get("compilerOptions")?.as_object().cloned())
    .unwrap_or_default();
  transpile_options_from_ende_json(compiler_options)
    .map_err(|err| err.to_string())
}

fn emit(
  url: &Url,
  media_type: MediaType,
  source: Arc<str>,
  options: &TranspileAndEmitOptions,
) -> Result<HotCode, String> {
  let parsed = deno_ast::parse_program(deno_ast::ParseParams {
    specifier: url.clone(),
    text: source.clone(),
    media_type,
    capture_tokens: false,
    scope_analysis: false,
    maybe_syntax: None,
  })
  .map_err(|err| err.to_string())?;
  if let Some(err) = invalid_syntax_parse_diagnostics(&parsed) {
    return Err(err.to_string());
  }
  if !media_type.is_emittable() {
    return Ok(HotCode {
      text: source,
      source_map: None,
    });
  }
  let (text, source_map) =
    transpile_for_ende_compile(parsed, deno_ast::ModuleKind::Esm, options)
      .map_err(|err| err.to_string())?;
  Ok(HotCode {
    source_map: (text != *source).then(|| source_map.into_bytes().into()),
    text: text.into(),
  })
}

/// The specifiers that code imports.
#[derive(Debug, Default, PartialEq, Eq)]
struct Imports {
  fixed: Vec<String>,
  /// With `import()`, unless the specifier is computed.
  dynamic: Vec<String>,
}

impl Imports {
  fn all(&self) -> impl Iterator<Item = &String> {
    self.fixed.iter().chain(&self.dynamic)
  }
}

impl Visit for Imports {
  noop_visit_type!();

  fn visit_import_decl(&mut self, node: &ast::ImportDecl) {
    self.fixed.push(node.src.value.to_string_lossy().into());
  }

  fn visit_named_export(&mut self, node: &ast::NamedExport) {
    if let Some(src) = &node.src {
      self.fixed.push(src.value.to_string_lossy().into());
    }
  }

  fn visit_export_all(&mut self, node: &ast::ExportAll) {
    self.fixed.push(node.src.value.to_string_lossy().into());
  }

  fn visit_call_expr(&mut self, node: &ast::CallExpr) {
    if matches!(node.callee, ast::Callee::Import(_))
      && let Some(arg) = node.args.first()
    {
      match &*arg.expr {
        ast::Expr::Lit(ast::Lit::Str(value)) => {
          self.dynamic.push(value.value.to_string_lossy().into());
        }
        ast::Expr::Tpl(template) if template.exprs.is_empty() => {
          let value = template.quasis[0].cooked.as_ref();
          let value = value.map(|value| value.to_string_lossy().into());
          self.dynamic.extend(value);
        }
        _ => {}
      }
    }
    node.visit_children_with(self);
  }
}

/// What JavaScript `code` imports: types are erased from it already.
fn imports(code: &str) -> Imports {
  let mut imports = Imports::default();
  let parsed = deno_ast::parse_program(deno_ast::ParseParams {
    specifier: Url::parse("file:///module.js").unwrap(),
    text: code.into(),
    media_type: MediaType::JavaScript,
    capture_tokens: false,
    scope_analysis: false,
    maybe_syntax: None,
  });
  // It has been parsed before, or V8 is going to report the error.
  if let Ok(parsed) = parsed {
    parsed.program_ref().visit_with(&mut imports);
  }
  imports
}
