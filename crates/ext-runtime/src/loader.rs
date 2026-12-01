//! Modules of a package, from memory: an `import` resolves only to another
//! `.js` or `.mjs` file of the package the host checked (a path relative to
//! the importing module, that never leaves the package), or to a virtual
//! `heronite:<module>` module the extension was granted. A bare name
//! (`lodash`), an absolute path, a URL or a `..` that climbs out of the
//! package is refused.
//!
//! Every module is compiled to bytecode before the extension's engine
//! starts ([`compile_package`]), in a throwaway runtime (compiling needs
//! `eval`, which the engine does not have); the engine's loader then loads
//! that bytecode. Nothing is read from disk.
//!
//! A virtual module exports `call(method, args)` and a `default` object
//! whose every method `m` is `args => call("m", args)`; both ask the host
//! for `<module>.<method>` and return a promise of its answer. When the
//! host named the operations the module answers, any other method name
//! throws a `TypeError` that lists the ones it has.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::sync::Arc;

use rquickjs::loader::{ImportAttributes, Loader, Resolver};
use rquickjs::module::WriteOptions;
use rquickjs::{Context, Ctx, Function, Module, Runtime};

use crate::describe;

/// What a virtual module's name starts with.
pub const VIRTUAL: &str = "heronite:";
/// Bytes of a package path.
const MAX_PATH: usize = 255;

/// The source of every virtual module. `import.meta.call` and
/// `import.meta.methods` are set by the loader, so only this module's code
/// can reach them. `methods` lists what the module answers (`get`,
/// `game.get`...) or is empty when any name is let through: a name that is
/// not in it throws a `TypeError` naming the ones that are, at the call
/// (a name with dots, as `store.game`, is a namespace of those that start
/// with it).
const VIRTUAL_SOURCE: &str = r#"
const call = import.meta.call;
const methods = import.meta.methods;
const name = import.meta.module;
export { call };
function namespace(prefix) {
  return new Proxy(Object.freeze({}), {
    get(_, key) {
      if (typeof key !== "string" || key === "then") return undefined;
      const path = prefix + key;
      if (methods.length === 0 || methods.includes(path)) return (args) => call(path, args);
      if (methods.some((m) => m.startsWith(path + "."))) return namespace(path + ".");
      const known = methods.filter((m) => m.startsWith(prefix)).map((m) => m.slice(prefix.length)).join(", ");
      throw new TypeError("heronite:" + name + " has no method \"" + path + "\" (it has: " + known + ")");
    },
  });
}
export default namespace("");
"#;

/// Whether `path` names a module (`.js` or `.mjs`); other files of a
/// package are data, never loaded as code.
pub fn is_module_path(path: &str) -> bool {
    path.ends_with(".js") || path.ends_with(".mjs")
}

/// `path` as a package path: relative, `/`-separated, with no empty, `.`
/// or `..` part, no `\`, `:` or control character.
pub fn check_path(path: &str) -> Result<(), String> {
    let ok = !path.is_empty()
        && path.len() <= MAX_PATH
        && !path.chars().any(|c| c == '\\' || c == ':' || c.is_control())
        && path.split('/').all(|p| !p.is_empty() && p != "." && p != "..");
    if ok {
        Ok(())
    } else {
        Err(format!("\"{}\" is not a path inside the package", path.chars().take(80).collect::<String>()))
    }
}

/// `name` as the name of a virtual module (`library`, `http`): lowercase
/// letters, digits, `-`, `_` and `.`, starting with a letter.
pub fn check_module_name(name: &str) -> Result<(), String> {
    let ok = name.len() <= 64
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_.".contains(&b));
    if ok {
        Ok(())
    } else {
        Err(format!("\"{}\" is not a module name such as library", name.chars().take(80).collect::<String>()))
    }
}

/// What `import name` in module `base` loads: a module of `files` or a
/// granted virtual one. The text of the error is for the author.
pub fn resolve(files: &BTreeSet<String>, granted: &[String], base: &str, name: &str) -> Result<String, String> {
    if let Some(module) = name.strip_prefix(VIRTUAL) {
        return if granted.iter().any(|g| g == module) {
            Ok(name.to_owned())
        } else {
            Err(format!("{name} is not granted to this extension (its manifest's permissions)"))
        };
    }
    if !(name.starts_with("./") || name.starts_with("../")) {
        return Err(format!("\"{name}\": only files of the package (\"./name.js\") and heronite: modules can be imported"));
    }
    if base.starts_with(VIRTUAL) || name.contains(['\\', '?', '#', ':']) {
        return Err(format!("\"{name}\" is not a path inside the package"));
    }
    let mut parts: Vec<&str> = base.split('/').collect();
    parts.pop();
    for part in name.split('/') {
        match part {
            "." => {}
            ".." => {
                if parts.pop().is_none() {
                    return Err(format!("\"{name}\" leaves the package"));
                }
            }
            "" => return Err(format!("\"{name}\" is not a path inside the package")),
            p => parts.push(p),
        }
    }
    let path = parts.join("/");
    if !is_module_path(&path) {
        return Err(format!("\"{name}\": only .js and .mjs files are modules"));
    }
    if !files.contains(&path) {
        return Err(format!("\"{name}\": the package has no file {path}"));
    }
    Ok(path)
}

/// The bytecode of a package's modules and of its granted virtual ones,
/// by the name they are loaded by.
pub(crate) struct Modules {
    bytecode: BTreeMap<String, Vec<u8>>,
}

impl Modules {
    pub(crate) fn get(&self, name: &str) -> Option<&[u8]> {
        self.bytecode.get(name).map(Vec::as_slice)
    }

    fn paths(&self) -> BTreeSet<String> {
        self.bytecode.keys().filter(|k| !k.starts_with(VIRTUAL)).cloned().collect()
    }
}

/// Compiles every module of `files` (path → text) and a virtual module for
/// each of `granted`. The engine resolves a module's imports when it
/// compiles it, so they are compiled together in one throwaway runtime
/// whose loader declares each from its text: an import [`resolve`] refuses
/// fails here, before anything runs.
pub(crate) fn compile_package(files: &BTreeMap<String, String>, granted: &[String]) -> Result<Modules, String> {
    for path in files.keys() {
        check_path(path)?;
    }
    for module in granted {
        check_module_name(module)?;
    }
    let paths: BTreeSet<String> = files.keys().filter(|p| is_module_path(p)).cloned().collect();
    let out = Rc::new(RefCell::new(BTreeMap::new()));
    let rt = Runtime::new().map_err(|e| e.to_string())?;
    rt.set_memory_limit(COMPILE_MEMORY);
    rt.set_loader(
        PackageResolver { files: paths.clone(), granted: granted.to_vec() },
        SourceLoader { files: files.clone(), out: out.clone() },
    );
    let ctx = Context::full(&rt).map_err(|e| e.to_string())?;
    let names = paths.iter().cloned().chain(granted.iter().map(|m| format!("{VIRTUAL}{m}")));
    let compiled = ctx.with(|ctx| -> Result<(), String> {
        for name in names {
            if out.borrow().contains_key(&name) {
                continue;
            }
            let source = source_of(files, &name).ok_or_else(|| format!("{name}: not a module of the package"))?;
            let module = Module::declare(ctx.clone(), name.as_str(), source).map_err(|e| format!("{name}: {}", describe(&ctx, e)))?;
            let code = module.write(WriteOptions::default()).map_err(|e| format!("{name}: {}", describe(&ctx, e)))?;
            out.borrow_mut().insert(name, code);
        }
        Ok(())
    });
    drop(ctx);
    drop(rt);
    compiled?;
    let bytecode = Rc::try_unwrap(out).map_or_else(|rc| rc.borrow().clone(), RefCell::into_inner);
    Ok(Modules { bytecode })
}

/// Memory of the runtime a package is compiled in.
const COMPILE_MEMORY: usize = 64 * 1024 * 1024;

/// The text of module `name`: a file of `files`, or a virtual module's.
fn source_of<'a>(files: &'a BTreeMap<String, String>, name: &str) -> Option<&'a str> {
    if name.starts_with(VIRTUAL) {
        Some(VIRTUAL_SOURCE)
    } else {
        files.get(name).map(String::as_str)
    }
}

/// The compiling runtime's loader: declares a module from its text and
/// keeps its bytecode.
struct SourceLoader {
    files: BTreeMap<String, String>,
    out: Rc<RefCell<BTreeMap<String, Vec<u8>>>>,
}

impl Loader for SourceLoader {
    fn load<'js>(&mut self, ctx: &Ctx<'js>, name: &str, attributes: Option<ImportAttributes<'js>>) -> rquickjs::Result<Module<'js>> {
        if attributes.is_some_and(|a| a.keys().next().is_some()) {
            return Err(rquickjs::Error::new_loading_message(name, "import attributes are not supported"));
        }
        let source =
            source_of(&self.files, name).ok_or_else(|| rquickjs::Error::new_loading_message(name, "not a module of the package"))?;
        let module = Module::declare(ctx.clone(), name, source)?;
        let code = module.write(WriteOptions::default())?;
        self.out.borrow_mut().insert(name.to_owned(), code);
        Ok(module)
    }
}

/// What a virtual module's `call` is: given its module's name, a function
/// `(method, args) => Promise` that asks the host.
pub(crate) trait Bridge: 'static {
    fn call_function<'js>(&self, ctx: &Ctx<'js>, module: &str) -> rquickjs::Result<Function<'js>>;

    /// The methods `module` answers; `None`: any name is let through.
    fn methods(&self, module: &str) -> Option<Vec<String>> {
        let _ = module;
        None
    }
}

/// The engine's resolver: [`resolve`] over the package's modules.
pub(crate) struct PackageResolver {
    files: BTreeSet<String>,
    granted: Vec<String>,
}

impl PackageResolver {
    pub(crate) fn new(modules: &Modules, granted: &[String]) -> Self {
        Self { files: modules.paths(), granted: granted.to_vec() }
    }
}

impl Resolver for PackageResolver {
    fn resolve<'js>(
        &mut self,
        _ctx: &Ctx<'js>,
        base: &str,
        name: &str,
        _attributes: Option<ImportAttributes<'js>>,
    ) -> rquickjs::Result<String> {
        resolve(&self.files, &self.granted, base, name).map_err(|m| rquickjs::Error::new_resolving_message(base, name, m))
    }
}

/// The engine's loader: the bytecode [`compile_package`] made.
pub(crate) struct PackageLoader<B> {
    modules: Arc<Modules>,
    bridge: B,
}

impl<B: Bridge> PackageLoader<B> {
    pub(crate) fn new(modules: Arc<Modules>, bridge: B) -> Self {
        Self { modules, bridge }
    }
}

impl<B: Bridge> Loader for PackageLoader<B> {
    fn load<'js>(&mut self, ctx: &Ctx<'js>, name: &str, attributes: Option<ImportAttributes<'js>>) -> rquickjs::Result<Module<'js>> {
        if attributes.is_some_and(|a| a.keys().next().is_some()) {
            return Err(rquickjs::Error::new_loading_message(name, "import attributes are not supported"));
        }
        let bytes = self.modules.get(name).ok_or_else(|| rquickjs::Error::new_loading_message(name, "not a module of the package"))?;
        // SAFETY: the bytes are what `compile_package` compiled in memory
        // with this build's engine from the text the host checked, never
        // read from disk. They live in `Modules`, which the engine keeps
        // until after its runtime is gone (`JS_READ_OBJ_ROM_DATA` keeps
        // pointing into them).
        let module = unsafe { Module::load(ctx.clone(), bytes) }?;
        if let Some(virtual_name) = name.strip_prefix(VIRTUAL) {
            let meta = module.meta()?;
            meta.set("call", self.bridge.call_function(ctx, virtual_name)?)?;
            meta.set("methods", self.bridge.methods(virtual_name).unwrap_or_default())?;
            meta.set("module", virtual_name)?;
        }
        Ok(module)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(paths: &[&str]) -> BTreeSet<String> {
        paths.iter().map(|p| (*p).to_owned()).collect()
    }

    #[test]
    fn imports_stay_inside_the_package() {
        let f = files(&["main.js", "lib/util.mjs", "lib/deep/x.js", "data.json"]);
        let granted = vec!["library".to_owned()];
        assert_eq!(resolve(&f, &granted, "main.js", "./lib/util.mjs").unwrap(), "lib/util.mjs");
        assert_eq!(resolve(&f, &granted, "lib/deep/x.js", "../util.mjs").unwrap(), "lib/util.mjs");
        assert_eq!(resolve(&f, &granted, "lib/util.mjs", "./deep/../../main.js").unwrap(), "main.js");
        assert_eq!(resolve(&f, &granted, "lib/util.mjs", "heronite:library").unwrap(), "heronite:library");
        for (base, name, why) in [
            ("main.js", "../main.js", "leaves"),
            ("lib/util.mjs", "../../main.js", "leaves"),
            ("main.js", "lodash", "only files"),
            ("main.js", "/etc/passwd.js", "only files"),
            ("main.js", "https://evil.example/x.js", "only files"),
            ("main.js", "file:///x.js", "only files"),
            ("main.js", "./data.json", "only .js"),
            ("main.js", "./missing.js", "no file"),
            ("main.js", ".//main.js", "not a path"),
            ("main.js", "./lib\\util.mjs", "not a path"),
            ("main.js", "heronite:fs", "not granted"),
            ("heronite:library", "./main.js", "not a path"),
        ] {
            let e = resolve(&f, &granted, base, name).unwrap_err();
            assert!(e.contains(why), "{base} imports {name}: {e}");
        }
    }

    #[test]
    fn package_paths_and_module_names_are_checked() {
        for good in ["main.js", "lib/a.mjs", "assets/icon.png"] {
            assert!(check_path(good).is_ok(), "{good}");
        }
        for bad in ["", "/main.js", "a//b.js", "./a.js", "../a.js", "a/../b.js", "c:/a.js", "a\\b.js", "a\nb.js"] {
            assert!(check_path(bad).is_err(), "{bad:?}");
        }
        for good in ["library", "http", "ui.toast", "kv_store-2"] {
            assert!(check_module_name(good).is_ok(), "{good}");
        }
        for bad in ["", "Library", "1http", "a/b", "a:b", &"x".repeat(65)] {
            assert!(check_module_name(bad).is_err(), "{bad:?}");
        }
        assert!(is_module_path("a.mjs") && is_module_path("a.js") && !is_module_path("a.json"));
    }

    #[test]
    fn a_package_compiles_its_modules_only() {
        let package =
            BTreeMap::from([("main.js".to_owned(), "export const a = 1;".to_owned()), ("notes.txt".to_owned(), "not code {".to_owned())]);
        let modules = compile_package(&package, &["library".to_owned()]).unwrap();
        assert!(modules.get("main.js").is_some() && modules.get("heronite:library").is_some());
        assert!(modules.get("notes.txt").is_none());
        assert_eq!(modules.paths(), files(&["main.js"]));
        let broken = BTreeMap::from([("main.js".to_owned(), "export const = ;".to_owned())]);
        assert!(compile_package(&broken, &[]).err().unwrap().starts_with("main.js: "));
        let escaping = BTreeMap::from([("../main.js".to_owned(), String::new())]);
        assert!(compile_package(&escaping, &[]).is_err());
    }
}
