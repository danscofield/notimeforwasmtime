//! Admission validator for trampolined Shopify Function wasm modules
//! (spec requirement 1, task 4).
//!
//! A module is accepted only if:
//!  1. it validates with a feature allowlist (see [`allowed_features`]);
//!  2. every import is either the provider's `memory` or a function the provider
//!     exports under `shopify_function_v2`, with an identical type;
//!  3. it exports only `_start`, `main` and `memory`, with `_start: () -> ()`,
//!     `memory` being its own memory (not the imported provider memory);
//!  4. it defines at most one memory and one funcref table, imports no table,
//!     global or tag, and uses no 64-bit or shared memory or table;
//!  5. it is within the configured size and count limits.
//!
//! All violations found are returned, not just the first. The provider module is
//! the trusted reference for what may be imported.

use std::collections::HashMap;
use std::fmt;

use wasmparser::{
    CompositeInnerType, ExternalKind, FuncType, MemoryType, Parser, Payload, RefType, TableType,
    TypeRef, Validator, WasmFeatures,
};

/// Module name the trampoline gives the provider (`shopify_function_v<major>`).
pub const PROVIDER_MODULE: &str = "shopify_function_v2";
/// Name of the provider's exported (and the guest's imported) memory.
pub const PROVIDER_MEMORY: &str = "memory";
/// Provider functions callable by a guest all start with this prefix.
pub const PROVIDER_FN_PREFIX: &str = "_shopify_function_";
/// The only names a module may export.
pub const ALLOWED_EXPORTS: [&str; 3] = ["_start", "main", "memory"];

/// Wasm features a trampolined module may use.
///
/// Measured on the trampolined examples with `wasm-tools validate` (task 4.3):
/// they need sign-extension, bulk-memory and multi-memory, plus
/// saturating-float-to-int for `echo` and `log-len`. They do not need
/// reference-types or multi-value. (The untrampolined modules do need
/// reference-types; the trampoline's walrus re-encoding removes that. If the
/// trampoline changes, re-run the audit.)
pub fn allowed_features() -> WasmFeatures {
    WasmFeatures::WASM1
        | WasmFeatures::SIGN_EXTENSION
        | WasmFeatures::SATURATING_FLOAT_TO_INT
        | WasmFeatures::BULK_MEMORY
        | WasmFeatures::MULTI_MEMORY
}

/// Size and count limits. The defaults are placeholders for a policy decision.
#[derive(Debug, Clone)]
pub struct Limits {
    pub max_module_bytes: usize,
    /// Limit on a defined memory's initial size, in 64 KiB pages.
    pub max_initial_memory_pages: u64,
    /// Limit on a defined memory's declared maximum, if it declares one. A
    /// module with no declared maximum is allowed: the runtime caps growth.
    pub max_declared_memory_pages: u64,
    pub max_functions: u32,
    pub max_table_elements: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_module_bytes: 2 * 1024 * 1024,
            max_initial_memory_pages: 256, // 16 MiB
            max_declared_memory_pages: 256,
            max_functions: 10_000,
            max_table_elements: 10_000,
        }
    }
}

/// Which rule a violation belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rule {
    Size,
    Parse,
    Validation,
    ImportModule,
    ImportNotProvided,
    ImportType,
    ImportKind,
    ExportNotAllowed,
    ExportType,
    MissingStart,
    MemoryCount,
    MemoryKind,
    TableCount,
    TableKind,
    Limit,
}

#[derive(Debug, Clone)]
pub struct Violation {
    pub rule: Rule,
    pub detail: String,
}

impl fmt::Display for Violation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}: {}", self.rule, self.detail)
    }
}

fn violation(rule: Rule, detail: impl Into<String>) -> Violation {
    Violation { rule, detail: detail.into() }
}

fn sig(f: &FuncType) -> String {
    let list = |v: &[wasmparser::ValType]| {
        v.iter().map(|t| format!("{t}")).collect::<Vec<_>>().join(", ")
    };
    format!("({}) -> ({})", list(f.params()), list(f.results()))
}

/// What the structural checks need from a module.
#[derive(Default)]
struct Info {
    types: Vec<Option<FuncType>>,
    imports: Vec<(String, String, TypeRef)>,
    /// Type index of every function: imported first, then defined.
    func_types: Vec<u32>,
    n_imported_funcs: usize,
    defined_functions: u32,
    memories: Vec<MemoryType>,
    n_imported_memories: usize,
    tables: Vec<TableType>,
    n_imported_tables: usize,
    exports: Vec<(String, ExternalKind, u32)>,
}

impl Info {
    fn parse(bytes: &[u8]) -> Result<Info, String> {
        let mut info = Info::default();
        for payload in Parser::new(0).parse_all(bytes) {
            match payload.map_err(|e| e.to_string())? {
                Payload::TypeSection(reader) => {
                    for group in reader {
                        let group = group.map_err(|e| e.to_string())?;
                        for sub in group.types() {
                            info.types.push(match &sub.composite_type.inner {
                                CompositeInnerType::Func(f) => Some(f.clone()),
                                _ => None,
                            });
                        }
                    }
                }
                Payload::ImportSection(reader) => {
                    for import in reader {
                        let import = import.map_err(|e| e.to_string())?;
                        match import.ty {
                            TypeRef::Func(t) => {
                                info.func_types.push(t);
                                info.n_imported_funcs += 1;
                            }
                            TypeRef::Memory(_) => info.n_imported_memories += 1,
                            TypeRef::Table(_) => info.n_imported_tables += 1,
                            _ => {}
                        }
                        // Imported memories and tables take the first indices.
                        match import.ty {
                            TypeRef::Memory(m) => info.memories.push(m),
                            TypeRef::Table(t) => info.tables.push(t),
                            _ => {}
                        }
                        info.imports.push((import.module.to_string(), import.name.to_string(), import.ty));
                    }
                }
                Payload::FunctionSection(reader) => {
                    for t in reader {
                        info.func_types.push(t.map_err(|e| e.to_string())?);
                        info.defined_functions += 1;
                    }
                }
                Payload::TableSection(reader) => {
                    for t in reader {
                        info.tables.push(t.map_err(|e| e.to_string())?.ty);
                    }
                }
                Payload::MemorySection(reader) => {
                    for m in reader {
                        info.memories.push(m.map_err(|e| e.to_string())?);
                    }
                }
                Payload::ExportSection(reader) => {
                    for e in reader {
                        let e = e.map_err(|e| e.to_string())?;
                        info.exports.push((e.name.to_string(), e.kind, e.index));
                    }
                }
                _ => {}
            }
        }
        Ok(info)
    }

    fn func_sig(&self, func_index: u32) -> Option<&FuncType> {
        let t = *self.func_types.get(func_index as usize)?;
        self.types.get(t as usize)?.as_ref()
    }

    fn type_sig(&self, type_index: u32) -> Option<&FuncType> {
        self.types.get(type_index as usize)?.as_ref()
    }
}

/// The trusted reference: what the provider exports.
pub struct Provider {
    funcs: HashMap<String, FuncType>,
}

impl Provider {
    /// Reads the provider's `_shopify_function_*` function exports and checks it
    /// exports `memory`.
    pub fn from_wasm(bytes: &[u8]) -> Result<Provider, String> {
        let info = Info::parse(bytes)?;
        let mut funcs = HashMap::new();
        let mut has_memory = false;
        for (name, kind, index) in &info.exports {
            match kind {
                ExternalKind::Func if name.starts_with(PROVIDER_FN_PREFIX) => {
                    let sig = info
                        .func_sig(*index)
                        .ok_or_else(|| format!("provider export `{name}` has no function type"))?;
                    funcs.insert(name.clone(), sig.clone());
                }
                ExternalKind::Memory if name == PROVIDER_MEMORY => has_memory = true,
                _ => {}
            }
        }
        if !has_memory {
            return Err(format!("provider does not export `{PROVIDER_MEMORY}`"));
        }
        if funcs.is_empty() {
            return Err(format!("provider exports no `{PROVIDER_FN_PREFIX}*` functions"));
        }
        Ok(Provider { funcs })
    }

    pub fn function_names(&self) -> impl Iterator<Item = &str> {
        self.funcs.keys().map(|s| s.as_str())
    }
}

/// Checks `bytes` against the admission rules. Returns every violation found.
pub fn admit(bytes: &[u8], provider: &Provider, limits: &Limits) -> Result<(), Vec<Violation>> {
    let mut out: Vec<Violation> = Vec::new();

    if bytes.len() > limits.max_module_bytes {
        out.push(violation(
            Rule::Size,
            format!("module is {} bytes, limit is {}", bytes.len(), limits.max_module_bytes),
        ));
        return Err(out); // do not parse an oversized module
    }

    let info = match Info::parse(bytes) {
        Ok(i) => i,
        Err(e) => {
            out.push(violation(Rule::Parse, e));
            return Err(out);
        }
    };

    // 1. Feature allowlist, via full validation.
    if let Err(e) = Validator::new_with_features(allowed_features()).validate_all(bytes) {
        out.push(violation(Rule::Validation, e.to_string()));
    }

    // 2. Imports.
    let mut imported_memories = 0;
    for (module, name, ty) in &info.imports {
        if module != PROVIDER_MODULE {
            out.push(violation(
                Rule::ImportModule,
                format!("import `{module}`.`{name}` is not from `{PROVIDER_MODULE}`"),
            ));
            continue;
        }
        match ty {
            TypeRef::Func(t) => match provider.funcs.get(name) {
                None => out.push(violation(
                    Rule::ImportNotProvided,
                    format!("`{PROVIDER_MODULE}`.`{name}` is not a function the provider exports"),
                )),
                Some(want) => match info.type_sig(*t) {
                    Some(got) if got == want => {}
                    Some(got) => out.push(violation(
                        Rule::ImportType,
                        format!("import `{name}` has type {}, provider exports {}", sig(got), sig(want)),
                    )),
                    None => out.push(violation(
                        Rule::ImportType,
                        format!("import `{name}` does not have a function type"),
                    )),
                },
            },
            TypeRef::Memory(m) => {
                imported_memories += 1;
                if name != PROVIDER_MEMORY {
                    out.push(violation(
                        Rule::ImportNotProvided,
                        format!("imported memory `{name}` is not the provider's `{PROVIDER_MEMORY}`"),
                    ));
                }
                if m.memory64 || m.shared {
                    out.push(violation(Rule::MemoryKind, "imported memory is 64-bit or shared"));
                }
            }
            TypeRef::Table(_) => {
                out.push(violation(Rule::ImportKind, format!("imported table `{name}` is not allowed")))
            }
            TypeRef::Global(_) => {
                out.push(violation(Rule::ImportKind, format!("imported global `{name}` is not allowed")))
            }
            _ => out.push(violation(Rule::ImportKind, format!("import `{name}` has a disallowed kind"))),
        }
    }

    // 3. Memories.
    let defined_memories = info.memories.len() - info.n_imported_memories;
    if defined_memories > 1 {
        out.push(violation(
            Rule::MemoryCount,
            format!("module defines {defined_memories} memories, at most 1 is allowed"),
        ));
    }
    if imported_memories > 1 {
        out.push(violation(Rule::MemoryCount, "module imports more than one memory"));
    }
    for m in info.memories.iter().skip(info.n_imported_memories) {
        if m.memory64 || m.shared {
            out.push(violation(Rule::MemoryKind, "defined memory is 64-bit or shared"));
        }
        if m.initial > limits.max_initial_memory_pages {
            out.push(violation(
                Rule::Limit,
                format!(
                    "initial memory is {} pages, limit is {}",
                    m.initial, limits.max_initial_memory_pages
                ),
            ));
        }
        if let Some(max) = m.maximum {
            if max > limits.max_declared_memory_pages {
                out.push(violation(
                    Rule::Limit,
                    format!(
                        "declared maximum memory is {max} pages, limit is {}",
                        limits.max_declared_memory_pages
                    ),
                ));
            }
        }
    }

    // 4. Tables (imported tables were already rejected above).
    let defined_tables = info.tables.len() - info.n_imported_tables;
    if defined_tables > 1 {
        out.push(violation(
            Rule::TableCount,
            format!("module defines {defined_tables} tables, at most 1 is allowed"),
        ));
    }
    for t in info.tables.iter().skip(info.n_imported_tables) {
        if t.element_type != RefType::FUNCREF {
            out.push(violation(Rule::TableKind, "table element type is not funcref"));
        }
        if t.table64 || t.shared {
            out.push(violation(Rule::TableKind, "table is 64-bit or shared"));
        }
        if t.initial > limits.max_table_elements {
            out.push(violation(
                Rule::Limit,
                format!("table has {} initial elements, limit is {}", t.initial, limits.max_table_elements),
            ));
        }
    }

    // 5. Function count.
    if info.defined_functions > limits.max_functions {
        out.push(violation(
            Rule::Limit,
            format!("module defines {} functions, limit is {}", info.defined_functions, limits.max_functions),
        ));
    }

    // 6. Exports.
    let mut has_start = false;
    for (name, kind, index) in &info.exports {
        if !ALLOWED_EXPORTS.contains(&name.as_str()) {
            out.push(violation(Rule::ExportNotAllowed, format!("export `{name}` is not allowed")));
            continue;
        }
        match (name.as_str(), kind) {
            ("_start", ExternalKind::Func) => {
                has_start = true;
                match info.func_sig(*index) {
                    Some(f) if f.params().is_empty() && f.results().is_empty() => {}
                    Some(f) => out.push(violation(
                        Rule::ExportType,
                        format!("`_start` has type {}, expected () -> ()", sig(f)),
                    )),
                    None => out.push(violation(Rule::ExportType, "`_start` has no function type")),
                }
            }
            ("main", ExternalKind::Func) => {}
            ("memory", ExternalKind::Memory) => {
                if (*index as usize) < info.n_imported_memories {
                    out.push(violation(
                        Rule::ExportType,
                        "`memory` re-exports the imported provider memory, expected the module's own",
                    ));
                }
            }
            (n, k) => out.push(violation(
                Rule::ExportType,
                format!("export `{n}` has kind {k:?}, which is not what that name must be"),
            )),
        }
    }
    if !has_start {
        out.push(violation(Rule::MissingStart, "module does not export `_start` as a function"));
    }

    if out.is_empty() {
        Ok(())
    } else {
        Err(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A small stand-in for the real provider (exports with the real names and
    /// types for the functions the tests use).
    fn provider() -> Provider {
        let wasm = wat::parse_str(
            r#"(module
              (memory (export "memory") 1)
              (func (export "_shopify_function_alloc") (param i32) (result i32) local.get 0)
              (func (export "_shopify_function_input_get") (result i64) i64.const 0)
              (func (export "_shopify_function_output_new_bool") (param i32) (result i32) local.get 0)
              (func (export "initialize") (param i32) (result i32) local.get 0)
            )"#,
        )
        .unwrap();
        Provider::from_wasm(&wasm).unwrap()
    }

    /// A valid trampolined-style module. `extra` is spliced in as additional
    /// module fields.
    fn module(extra: &str) -> Vec<u8> {
        wat::parse_str(format!(
            r#"(module
              (import "shopify_function_v2" "memory" (memory 1))
              (import "shopify_function_v2" "_shopify_function_alloc" (func (param i32) (result i32)))
              (import "shopify_function_v2" "_shopify_function_input_get" (func (result i64)))
              (memory (export "memory") 1)
              (table 4 funcref)
              (func (export "_start"))
              (func (export "main") (param i32 i32) (result i32) i32.const 0)
              {extra}
            )"#
        ))
        .unwrap()
    }

    fn rules(bytes: &[u8]) -> Vec<Rule> {
        match admit(bytes, &provider(), &Limits::default()) {
            Ok(()) => vec![],
            Err(v) => v.into_iter().map(|v| v.rule).collect(),
        }
    }

    fn rejects(bytes: &[u8], rule: Rule) {
        let got = rules(bytes);
        assert!(got.contains(&rule), "expected {rule:?}, got {got:?}");
    }

    #[test]
    fn accepts_a_valid_module() {
        assert_eq!(rules(&module("")), vec![]);
    }

    #[test]
    fn accepts_a_module_that_does_not_import_the_provider_memory() {
        let wasm = wat::parse_str(
            r#"(module (memory (export "memory") 1) (func (export "_start")))"#,
        )
        .unwrap();
        assert_eq!(rules(&wasm), vec![]);
    }

    // Imports
    #[test]
    fn rejects_import_from_another_module() {
        let wasm = wat::parse_str(
            r#"(module (import "env" "f" (func)) (memory (export "memory") 1) (func (export "_start")))"#,
        )
        .unwrap();
        rejects(&wasm, Rule::ImportModule);
    }

    #[test]
    fn rejects_import_the_provider_does_not_export() {
        let wasm = wat::parse_str(
            r#"(module (import "shopify_function_v2" "_shopify_function_nope" (func))
               (func (export "_start")))"#,
        )
        .unwrap();
        rejects(&wasm, Rule::ImportNotProvided);
    }

    #[test]
    fn rejects_untrampolined_import_names() {
        // The pre-trampoline names have no leading underscore.
        let wasm = wat::parse_str(
            r#"(module (import "shopify_function_v2" "shopify_function_input_get" (func (result i64)))
               (func (export "_start")))"#,
        )
        .unwrap();
        rejects(&wasm, Rule::ImportNotProvided);
    }

    #[test]
    fn rejects_import_with_the_wrong_type() {
        let wasm = wat::parse_str(
            r#"(module (import "shopify_function_v2" "_shopify_function_alloc" (func (param i64) (result i32)))
               (func (export "_start")))"#,
        )
        .unwrap();
        let err = admit(&wasm, &provider(), &Limits::default()).unwrap_err();
        let v = err.iter().find(|v| v.rule == Rule::ImportType).expect("ImportType");
        assert!(v.detail.contains("(i64) -> (i32)") && v.detail.contains("(i32) -> (i32)"), "{v}");
    }

    #[test]
    fn rejects_imported_table_global_and_foreign_memory() {
        for imp in [
            r#"(import "shopify_function_v2" "t" (table 1 funcref))"#,
            r#"(import "shopify_function_v2" "g" (global i32))"#,
        ] {
            let wasm = wat::parse_str(format!("(module {imp} (func (export \"_start\")))")).unwrap();
            rejects(&wasm, Rule::ImportKind);
        }
        let wasm = wat::parse_str(
            r#"(module (import "shopify_function_v2" "other" (memory 1)) (func (export "_start")))"#,
        )
        .unwrap();
        rejects(&wasm, Rule::ImportNotProvided);
    }

    #[test]
    fn rejects_imported_memory64_and_shared_memory() {
        let wasm = wat::parse_str(
            r#"(module (import "shopify_function_v2" "memory" (memory i64 1)) (func (export "_start")))"#,
        )
        .unwrap();
        rejects(&wasm, Rule::MemoryKind);
    }

    // Memories and tables
    #[test]
    fn rejects_a_second_defined_memory() {
        let wasm = wat::parse_str(
            r#"(module (memory 1) (memory 1) (func (export "_start")))"#,
        )
        .unwrap();
        rejects(&wasm, Rule::MemoryCount);
    }

    #[test]
    fn rejects_a_second_table() {
        rejects(&module("(table 1 funcref)"), Rule::TableCount);
    }

    #[test]
    fn rejects_an_externref_table() {
        let wasm = wat::parse_str(r#"(module (table 1 externref) (func (export "_start")))"#).unwrap();
        // Either the feature check or the element-type rule rejects it.
        assert!(!rules(&wasm).is_empty());
    }

    #[test]
    fn rejects_shared_and_64bit_memory() {
        let shared = wat::parse_str(r#"(module (memory 1 1 shared) (func (export "_start")))"#).unwrap();
        let rs = rules(&shared);
        assert!(rs.contains(&Rule::MemoryKind) && rs.contains(&Rule::Validation), "{rs:?}");
        let m64 = wat::parse_str(r#"(module (memory i64 1) (func (export "_start")))"#).unwrap();
        rejects(&m64, Rule::MemoryKind);
    }

    // Exports
    #[test]
    fn rejects_a_disallowed_export() {
        rejects(&module(r#"(func (export "extra"))"#), Rule::ExportNotAllowed);
        rejects(&module(r#"(global (export "g") i32 (i32.const 0))"#), Rule::ExportNotAllowed);
    }

    #[test]
    fn rejects_start_with_the_wrong_type() {
        let wasm = wat::parse_str(
            r#"(module (memory (export "memory") 1) (func (export "_start") (result i32) i32.const 0))"#,
        )
        .unwrap();
        rejects(&wasm, Rule::ExportType);
    }

    #[test]
    fn rejects_a_missing_start() {
        let wasm = wat::parse_str(r#"(module (memory (export "memory") 1))"#).unwrap();
        rejects(&wasm, Rule::MissingStart);
    }

    #[test]
    fn rejects_re_exporting_the_provider_memory() {
        let wasm = wat::parse_str(
            r#"(module (import "shopify_function_v2" "memory" (memory 1))
               (export "memory" (memory 0)) (func (export "_start")))"#,
        )
        .unwrap();
        rejects(&wasm, Rule::ExportType);
    }

    // Features
    #[test]
    fn rejects_disallowed_proposals() {
        let cases = [
            ("simd", r#"(func (result v128) v128.const i64x2 0 0)"#),
            ("tail call", r#"(func return_call 0)"#),
            ("multi-value", r#"(func (result i32 i32) i32.const 0 i32.const 0)"#),
            ("reference types", r#"(func (result externref) ref.null extern)"#),
        ];
        for (name, body) in cases {
            let wasm = wat::parse_str(format!(
                r#"(module (memory (export "memory") 1) (func (export "_start")) {body})"#
            ))
            .unwrap();
            rejects(&wasm, Rule::Validation);
            let _ = name;
        }
    }

    #[test]
    fn allows_the_features_the_examples_use() {
        let body = r#"
          (func (param i32) (result i32) local.get 0 i32.extend8_s)
          (func (param f64) (result i32) local.get 0 i32.trunc_sat_f64_s)
          (func (param i32 i32 i32) local.get 0 local.get 1 local.get 2 memory.copy)
          (func (param i32 i32 i32) local.get 0 local.get 1 local.get 2 memory.fill)"#;
        assert_eq!(rules(&module(body)), vec![]);
        // Cross-memory copy needs multi-memory (what the trampoline emits).
        let cross = r#"(func (param i32 i32 i32)
            local.get 0 local.get 1 local.get 2 memory.copy 1 0)"#;
        let wasm = wat::parse_str(format!(
            r#"(module (import "shopify_function_v2" "memory" (memory 1))
               (memory (export "memory") 1) (func (export "_start")) {cross})"#
        ))
        .unwrap();
        assert_eq!(rules(&wasm), vec![]);
    }

    // Limits
    #[test]
    fn rejects_oversized_modules_without_parsing_them() {
        let limits = Limits { max_module_bytes: 10, ..Limits::default() };
        let err = admit(&module(""), &provider(), &limits).unwrap_err();
        assert_eq!(err.len(), 1);
        assert_eq!(err[0].rule, Rule::Size);
    }

    #[test]
    fn rejects_memory_over_the_limit() {
        let wasm = wat::parse_str(r#"(module (memory (export "memory") 300) (func (export "_start")))"#).unwrap();
        rejects(&wasm, Rule::Limit);
        let wasm = wat::parse_str(r#"(module (memory (export "memory") 1 300) (func (export "_start")))"#).unwrap();
        rejects(&wasm, Rule::Limit);
    }

    #[test]
    fn allows_a_memory_with_no_declared_maximum() {
        let wasm = wat::parse_str(r#"(module (memory (export "memory") 17) (func (export "_start")))"#).unwrap();
        assert_eq!(rules(&wasm), vec![]);
    }

    #[test]
    fn rejects_too_many_functions_and_big_tables() {
        let limits = Limits { max_functions: 2, max_table_elements: 3, ..Limits::default() };
        let err = admit(&module("(func)"), &provider(), &limits).unwrap_err();
        assert!(err.iter().filter(|v| v.rule == Rule::Limit).count() >= 2, "{err:?}");
    }

    // Reporting
    #[test]
    fn reports_every_violation_with_a_reason() {
        let wasm = wat::parse_str(
            r#"(module (import "env" "f" (func)) (memory 1) (memory 1) (func (export "extra")))"#,
        )
        .unwrap();
        let err = admit(&wasm, &provider(), &Limits::default()).unwrap_err();
        let rules: Vec<_> = err.iter().map(|v| v.rule).collect();
        for want in [Rule::ImportModule, Rule::MemoryCount, Rule::ExportNotAllowed, Rule::MissingStart] {
            assert!(rules.contains(&want), "missing {want:?} in {rules:?}");
        }
        assert!(err.iter().all(|v| !v.detail.is_empty()));
    }

    #[test]
    fn rejects_garbage() {
        let err = admit(b"not wasm", &provider(), &Limits::default()).unwrap_err();
        assert_eq!(err[0].rule, Rule::Parse);
    }
}
