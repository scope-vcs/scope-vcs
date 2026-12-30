use crate::{
    model::{EdgeKind, EdgePrecision},
    paths,
};
use proc_macro2::{Spacing, TokenStream, TokenTree};
use scope_dependency_analyzer::file_memory::FileMemory;
use serde::{Deserialize, Serialize};
use syn::{
    Arm, Attribute, Block, Expr, ExprLit, ExprMacro, ImplItemConst, ImplItemFn, ImplItemMacro,
    ImplItemType, ItemConst, ItemEnum, ItemExternCrate, ItemFn, ItemForeignMod, ItemImpl,
    ItemMacro, ItemMod, ItemStatic, ItemStruct, ItemTrait, ItemTraitAlias, ItemType, ItemUnion,
    ItemUse, Lit, Local, Macro, Meta, MetaList, StmtMacro, Token, TraitItemConst, TraitItemFn,
    TraitItemMacro, TraitItemType, UseTree, parse::Parser, punctuated::Punctuated, visit::Visit,
};

const SOURCE_INCLUDE_MACRO: &str = "include";
const INCLUDE_MACROS: &[&str] = &[SOURCE_INCLUDE_MACRO, "include_str", "include_bytes"];
const MANIFEST_DIR_VARIABLE: &str = "CARGO_MANIFEST_DIR";

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub(crate) enum ModuleTarget {
    Explicit(String),
    Named { directory: String, name: String },
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub(crate) struct ModuleDeclaration {
    pub(crate) target: ModuleTarget,
    pub(crate) test_only: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub(crate) enum IncludeKind {
    RustSource,
    Data,
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub(crate) struct IncludedFile {
    pub(crate) path: String,
    pub(crate) kind: IncludeKind,
    pub(crate) precision: EdgePrecision,
    pub(crate) test_only: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub(crate) struct CrateReference {
    pub(crate) name: String,
    pub(crate) kind: EdgeKind,
    pub(crate) precision: EdgePrecision,
    pub(crate) test_only: bool,
}

#[derive(Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) struct SourceFindings {
    pub(crate) modules: Vec<ModuleDeclaration>,
    pub(crate) includes: Vec<IncludedFile>,
    pub(crate) crate_references: Vec<CrateReference>,
    pub(crate) gaps: Vec<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) enum SourceSyntax {
    Module,
    Inclusion,
}

pub(crate) struct SourceContext<'a> {
    pub(crate) file: &'a str,
    pub(crate) syntax: SourceSyntax,
    pub(crate) module_directory: &'a str,
    pub(crate) package_directory: &'a str,
    pub(crate) test_only: bool,
}

pub(crate) fn analyze_source(
    context: &SourceContext<'_>,
    memory: &FileMemory,
    read: impl FnOnce() -> Result<String, String>,
) -> Result<SourceFindings, String> {
    let SourceContext {
        file,
        syntax,
        module_directory,
        package_directory,
        test_only,
    } = context;
    let included = *syntax == SourceSyntax::Inclusion;
    let seen_as = [
        b"rust",
        module_directory.as_bytes(),
        package_directory.as_bytes(),
        &[u8::from(included), u8::from(*test_only)],
    ];
    memory.findings(file, &seen_as, || parse_and_collect(&read()?, context))
}

fn parse_and_collect(source: &str, context: &SourceContext<'_>) -> Result<SourceFindings, String> {
    let parsed = parse_source(source, context.syntax)?;
    let test_only = context.test_only
        || matches!(&parsed, ParsedSource::Items(file) if file.attrs.iter().any(requires_cfg_test));
    let mut collector = Collector {
        context,
        inline_directories: Vec::new(),
        cfg_test_depth: usize::from(test_only),
        findings: SourceFindings::default(),
    };
    match &parsed {
        ParsedSource::Items(file) => collector.visit_file(file),
        ParsedSource::Statements(block) => collector.visit_block(block),
    }
    let mut findings = collector.findings;
    findings.modules.sort();
    findings.modules.dedup();
    findings.includes.sort();
    findings.includes.dedup();
    findings.crate_references.sort();
    findings.crate_references.dedup();
    findings.gaps.sort();
    findings.gaps.dedup();
    Ok(findings)
}

enum ParsedSource {
    Items(syn::File),
    Statements(Block),
}

fn parse_source(source: &str, syntax: SourceSyntax) -> Result<ParsedSource, String> {
    let items_error = match syn::parse_file(source) {
        Ok(file) => return Ok(ParsedSource::Items(file)),
        Err(error) => error,
    };
    if syntax == SourceSyntax::Inclusion
        && let Ok(block) = syn::parse_str::<Block>(&format!("{{\n{source}\n}}"))
    {
        return Ok(ParsedSource::Statements(block));
    }
    Err(format!("Rust syntax error: {items_error}"))
}

struct Collector<'a> {
    context: &'a SourceContext<'a>,
    inline_directories: Vec<String>,
    cfg_test_depth: usize,
    findings: SourceFindings,
}

impl Collector<'_> {
    fn test_only(&self) -> bool {
        self.cfg_test_depth > 0
    }

    fn lookup_directory(&self) -> &str {
        self.inline_directories
            .last()
            .map_or(self.context.module_directory, String::as_str)
    }

    fn explicit_path_directory(&self) -> &str {
        self.inline_directories
            .last()
            .map_or(paths::parent_directory(self.context.file), String::as_str)
    }

    fn gap(&mut self, reason: String) {
        self.findings.gaps.push(reason);
    }

    fn path_attribute(&mut self, attributes: &[Attribute], module: &str) -> Option<String> {
        let mut found = None;
        for attribute in attributes {
            if attribute.path().is_ident("path") {
                match &attribute.meta {
                    Meta::NameValue(pair) => match string_literal(&pair.value) {
                        Some(path) => found = Some(path),
                        None => self.gap(format!(
                            "Module {module} has a non-literal #[path] attribute."
                        )),
                    },
                    Meta::Path(_) | Meta::List(_) => {
                        self.gap(format!(
                            "Module {module} has a malformed #[path] attribute."
                        ));
                    }
                }
            } else if attribute.path().is_ident("cfg_attr")
                && tokens_contain_ident(&attribute_tokens(attribute), "path")
            {
                self.gap(format!(
                    "Module {module} uses a conditional #[path] attribute that is not resolved."
                ));
            }
        }
        found
    }

    fn join_or_gap(&mut self, base: &str, relative: &str, what: &str) -> Option<String> {
        let joined = paths::join(base, relative);
        if joined.is_none() {
            self.gap(format!("{what} path {relative:?} escapes the snapshot."));
        }
        joined
    }

    fn include(&mut self, name: &str, tokens: TokenStream, precision: EdgePrecision) {
        let file_directory = paths::parent_directory(self.context.file).to_owned();
        let resolved = match include_argument(tokens) {
            Some(IncludeArgument::Relative(path)) => self.join_or_gap(&file_directory, &path, name),
            Some(IncludeArgument::ManifestRelative(path)) => {
                let package_directory = self.context.package_directory;
                self.join_or_gap(package_directory, &path, name)
            }
            None => {
                self.gap(format!(
                    "{name}! uses a non-literal path that is not resolved."
                ));
                None
            }
        };
        let kind = if name == SOURCE_INCLUDE_MACRO {
            IncludeKind::RustSource
        } else {
            IncludeKind::Data
        };
        let test_only = self.test_only();
        self.findings
            .includes
            .extend(resolved.map(|path| IncludedFile {
                path,
                kind,
                precision,
                test_only,
            }));
    }

    fn crate_reference(&mut self, name: &str, kind: EdgeKind, precision: EdgePrecision) {
        let name = name.strip_prefix("r#").unwrap_or(name);
        if matches!(name, "crate" | "self" | "super" | "Self") {
            return;
        }
        let test_only = self.test_only();
        self.findings.crate_references.push(CrateReference {
            name: name.to_owned(),
            kind,
            precision,
            test_only,
        });
    }

    fn scan_macro_tokens(&mut self, tokens: TokenStream, include_precision: EdgePrecision) {
        let trees: Vec<TokenTree> = tokens.into_iter().collect();
        for (index, tree) in trees.iter().enumerate() {
            match tree {
                TokenTree::Group(group) => {
                    self.scan_macro_tokens(group.stream(), include_precision);
                }
                TokenTree::Ident(ident) => {
                    self.scan_macro_ident(&trees, index, &ident.to_string(), include_precision);
                }
                TokenTree::Punct(_) | TokenTree::Literal(_) => {}
            }
        }
    }

    fn scan_macro_ident(
        &mut self,
        trees: &[TokenTree],
        index: usize,
        ident: &str,
        include_precision: EdgePrecision,
    ) {
        let previous_is_path = index > 0 && is_punct(&trees[index - 1], ':');
        if INCLUDE_MACROS.contains(&ident)
            && trees.get(index + 1).is_some_and(|tree| is_punct(tree, '!'))
            && !previous_is_path
        {
            if let Some(TokenTree::Group(group)) = trees.get(index + 2) {
                self.include(ident, group.stream(), include_precision);
            }
        } else if ident == "mod"
            && matches!(trees.get(index + 1), Some(TokenTree::Ident(_)))
            && trees.get(index + 2).is_some_and(|tree| is_punct(tree, ';'))
        {
            self.gap("A module declared inside a macro invocation is not resolved.".to_owned());
        } else if !previous_is_path
            && matches!(trees.get(index + 1), Some(TokenTree::Punct(punct)) if punct.as_char() == ':' && punct.spacing() == Spacing::Joint)
            && trees.get(index + 2).is_some_and(|tree| is_punct(tree, ':'))
        {
            self.crate_reference(ident, EdgeKind::CrateReference, EdgePrecision::Heuristic);
        }
    }

    fn use_tree(&mut self, tree: &UseTree, leading_colon: bool) {
        let precision = if leading_colon {
            EdgePrecision::Confirmed
        } else {
            EdgePrecision::Heuristic
        };
        match tree {
            UseTree::Path(path) => {
                self.crate_reference(&path.ident.to_string(), EdgeKind::CrateReference, precision);
            }
            UseTree::Name(name) => {
                self.crate_reference(&name.ident.to_string(), EdgeKind::CrateReference, precision);
            }
            UseTree::Rename(rename) => {
                self.crate_reference(
                    &rename.ident.to_string(),
                    EdgeKind::CrateReference,
                    precision,
                );
            }
            UseTree::Group(group) => {
                for item in &group.items {
                    self.use_tree(item, leading_colon);
                }
            }
            UseTree::Glob(_) => {}
        }
    }
}

impl Collector<'_> {
    fn cfg_scoped(&mut self, attributes: &[Attribute], walk: impl FnOnce(&mut Self)) {
        self.test_scoped(attributes.iter().any(requires_cfg_test), walk);
    }

    fn test_scoped(&mut self, test_only: bool, walk: impl FnOnce(&mut Self)) {
        let depth = usize::from(test_only);
        self.cfg_test_depth += depth;
        walk(self);
        self.cfg_test_depth -= depth;
    }

    fn mod_item(&mut self, node: &ItemMod) {
        let name = node.ident.to_string();
        let name = name.strip_prefix("r#").unwrap_or(&name).to_owned();
        let explicit = self.path_attribute(&node.attrs, &name);
        if node.content.is_some() {
            let directory = match explicit {
                Some(path) => {
                    let base = self.explicit_path_directory().to_owned();
                    self.join_or_gap(&base, &path, "Inline module")
                }
                None => paths::join(self.lookup_directory(), &name),
            };
            self.inline_directories.push(directory.unwrap_or_default());
            syn::visit::visit_item_mod(self, node);
            self.inline_directories.pop();
            return;
        }
        let target = match explicit {
            Some(path) => {
                let base = self.explicit_path_directory().to_owned();
                self.join_or_gap(&base, &path, "Module")
                    .map(ModuleTarget::Explicit)
            }
            None => Some(ModuleTarget::Named {
                directory: self.lookup_directory().to_owned(),
                name,
            }),
        };
        let test_only = self.test_only();
        self.findings
            .modules
            .extend(target.map(|target| ModuleDeclaration { target, test_only }));
        syn::visit::visit_item_mod(self, node);
    }

    fn use_item(&mut self, node: &ItemUse) {
        self.use_tree(&node.tree, node.leading_colon.is_some());
        syn::visit::visit_item_use(self, node);
    }

    fn extern_crate_item(&mut self, node: &ItemExternCrate) {
        self.crate_reference(
            &node.ident.to_string(),
            EdgeKind::ExternCrate,
            EdgePrecision::Confirmed,
        );
        syn::visit::visit_item_extern_crate(self, node);
    }
}

macro_rules! cfg_scoped_items {
    ($($method:ident($node:ty) => $walk:path;)*) => {
        $(
            fn $method(&mut self, node: &'ast $node) {
                self.cfg_scoped(&node.attrs, |collector| $walk(collector, node));
            }
        )*
    };
}

impl<'ast> Visit<'ast> for Collector<'_> {
    cfg_scoped_items! {
        visit_arm(Arm) => syn::visit::visit_arm;
        visit_impl_item_const(ImplItemConst) => syn::visit::visit_impl_item_const;
        visit_impl_item_fn(ImplItemFn) => syn::visit::visit_impl_item_fn;
        visit_impl_item_macro(ImplItemMacro) => syn::visit::visit_impl_item_macro;
        visit_impl_item_type(ImplItemType) => syn::visit::visit_impl_item_type;
        visit_item_const(ItemConst) => syn::visit::visit_item_const;
        visit_item_enum(ItemEnum) => syn::visit::visit_item_enum;
        visit_item_extern_crate(ItemExternCrate) => Collector::extern_crate_item;
        visit_item_foreign_mod(ItemForeignMod) => syn::visit::visit_item_foreign_mod;
        visit_item_impl(ItemImpl) => syn::visit::visit_item_impl;
        visit_item_macro(ItemMacro) => syn::visit::visit_item_macro;
        visit_item_mod(ItemMod) => Collector::mod_item;
        visit_item_static(ItemStatic) => syn::visit::visit_item_static;
        visit_item_struct(ItemStruct) => syn::visit::visit_item_struct;
        visit_item_trait(ItemTrait) => syn::visit::visit_item_trait;
        visit_item_trait_alias(ItemTraitAlias) => syn::visit::visit_item_trait_alias;
        visit_item_type(ItemType) => syn::visit::visit_item_type;
        visit_item_union(ItemUnion) => syn::visit::visit_item_union;
        visit_item_use(ItemUse) => Collector::use_item;
        visit_local(Local) => syn::visit::visit_local;
        visit_stmt_macro(StmtMacro) => syn::visit::visit_stmt_macro;
        visit_trait_item_const(TraitItemConst) => syn::visit::visit_trait_item_const;
        visit_trait_item_fn(TraitItemFn) => syn::visit::visit_trait_item_fn;
        visit_trait_item_macro(TraitItemMacro) => syn::visit::visit_trait_item_macro;
        visit_trait_item_type(TraitItemType) => syn::visit::visit_trait_item_type;
    }

    fn visit_expr(&mut self, node: &'ast Expr) {
        self.cfg_scoped(expr_attrs(node), |collector| {
            syn::visit::visit_expr(collector, node);
        });
    }

    fn visit_item_fn(&mut self, node: &'ast ItemFn) {
        let test_only = node
            .attrs
            .iter()
            .any(|attribute| requires_cfg_test(attribute) || is_test_harness_attribute(attribute));
        self.test_scoped(test_only, |collector| {
            syn::visit::visit_item_fn(collector, node);
        });
    }

    fn visit_macro(&mut self, node: &'ast Macro) {
        let segments = &node.path.segments;
        let name = segments
            .last()
            .map(|segment| segment.ident.to_string())
            .unwrap_or_default();
        let qualified = segments.len() == 1
            || segments.first().is_some_and(|segment| {
                matches!(segment.ident.to_string().as_str(), "std" | "core")
            });
        if INCLUDE_MACROS.contains(&name.as_str()) && qualified {
            self.include(&name, node.tokens.clone(), EdgePrecision::Confirmed);
        } else if node.path.is_ident("macro_rules") {
            self.scan_macro_tokens(node.tokens.clone(), EdgePrecision::Heuristic);
        } else {
            self.scan_macro_tokens(node.tokens.clone(), EdgePrecision::Confirmed);
        }
        syn::visit::visit_macro(self, node);
    }

    fn visit_meta_list(&mut self, node: &'ast MetaList) {
        self.scan_macro_tokens(node.tokens.clone(), EdgePrecision::Confirmed);
        syn::visit::visit_meta_list(self, node);
    }

    fn visit_path(&mut self, node: &'ast syn::Path) {
        if let Some(first) = node.segments.first()
            && (node.leading_colon.is_some() || node.segments.len() > 1)
        {
            let precision = if node.leading_colon.is_some() {
                EdgePrecision::Confirmed
            } else {
                EdgePrecision::Heuristic
            };
            self.crate_reference(
                &first.ident.to_string(),
                EdgeKind::CrateReference,
                precision,
            );
        }
        syn::visit::visit_path(self, node);
    }
}

fn expr_attrs(expr: &Expr) -> &[Attribute] {
    match expr {
        Expr::Array(node) => &node.attrs,
        Expr::Assign(node) => &node.attrs,
        Expr::Async(node) => &node.attrs,
        Expr::Await(node) => &node.attrs,
        Expr::Binary(node) => &node.attrs,
        Expr::Block(node) => &node.attrs,
        Expr::Break(node) => &node.attrs,
        Expr::Call(node) => &node.attrs,
        Expr::Cast(node) => &node.attrs,
        Expr::Closure(node) => &node.attrs,
        Expr::Const(node) => &node.attrs,
        Expr::Continue(node) => &node.attrs,
        Expr::Field(node) => &node.attrs,
        Expr::ForLoop(node) => &node.attrs,
        Expr::Group(node) => &node.attrs,
        Expr::If(node) => &node.attrs,
        Expr::Index(node) => &node.attrs,
        Expr::Infer(node) => &node.attrs,
        Expr::Let(node) => &node.attrs,
        Expr::Lit(node) => &node.attrs,
        Expr::Loop(node) => &node.attrs,
        Expr::Macro(node) => &node.attrs,
        Expr::Match(node) => &node.attrs,
        Expr::MethodCall(node) => &node.attrs,
        Expr::Paren(node) => &node.attrs,
        Expr::Path(node) => &node.attrs,
        Expr::Range(node) => &node.attrs,
        Expr::RawAddr(node) => &node.attrs,
        Expr::Reference(node) => &node.attrs,
        Expr::Repeat(node) => &node.attrs,
        Expr::Return(node) => &node.attrs,
        Expr::Struct(node) => &node.attrs,
        Expr::Try(node) => &node.attrs,
        Expr::TryBlock(node) => &node.attrs,
        Expr::Tuple(node) => &node.attrs,
        Expr::Unary(node) => &node.attrs,
        Expr::Unsafe(node) => &node.attrs,
        Expr::While(node) => &node.attrs,
        Expr::Yield(node) => &node.attrs,
        Expr::Verbatim(_) | _ => &[],
    }
}

enum IncludeArgument {
    Relative(String),
    ManifestRelative(String),
}

fn include_argument(tokens: TokenStream) -> Option<IncludeArgument> {
    let arguments = Punctuated::<Expr, Token![,]>::parse_terminated
        .parse2(tokens)
        .ok()?;
    let [argument] = arguments.iter().collect::<Vec<_>>()[..] else {
        return None;
    };
    if let Some(path) = string_literal(argument) {
        return Some(IncludeArgument::Relative(path));
    }
    let Expr::Macro(ExprMacro { mac, .. }) = argument else {
        return None;
    };
    if !mac.path.is_ident("concat") {
        return None;
    }
    let parts = Punctuated::<Expr, Token![,]>::parse_terminated
        .parse2(mac.tokens.clone())
        .ok()?;
    let mut parts = parts.iter().peekable();
    let manifest_relative = parts.peek().is_some_and(|first| is_manifest_dir(first));
    if manifest_relative {
        parts.next();
    }
    let path = parts
        .map(string_literal)
        .collect::<Option<Vec<_>>>()?
        .concat();
    Some(if manifest_relative {
        IncludeArgument::ManifestRelative(path.trim_start_matches('/').to_owned())
    } else {
        IncludeArgument::Relative(path)
    })
}

fn is_manifest_dir(expression: &Expr) -> bool {
    let Expr::Macro(ExprMacro { mac, .. }) = expression else {
        return false;
    };
    mac.path.is_ident("env")
        && syn::parse2::<syn::LitStr>(mac.tokens.clone())
            .is_ok_and(|name| name.value() == MANIFEST_DIR_VARIABLE)
}

fn string_literal(expression: &Expr) -> Option<String> {
    if let Expr::Lit(ExprLit {
        lit: Lit::Str(literal),
        ..
    }) = expression
    {
        Some(literal.value())
    } else {
        None
    }
}

fn requires_cfg_test(attribute: &Attribute) -> bool {
    attribute.path().is_ident("cfg")
        && attribute
            .parse_args::<Meta>()
            .is_ok_and(|predicate| cfg_predicate_requires_test(&predicate))
}

fn is_test_harness_attribute(attribute: &Attribute) -> bool {
    attribute
        .path()
        .segments
        .last()
        .is_some_and(|segment| segment.ident == "test" || segment.ident == "bench")
}

fn cfg_predicate_requires_test(predicate: &Meta) -> bool {
    match predicate {
        Meta::Path(path) => path.is_ident("test"),
        Meta::List(list) => {
            let Ok(operands) =
                list.parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated)
            else {
                return false;
            };
            if list.path.is_ident("all") {
                operands.iter().any(cfg_predicate_requires_test)
            } else if list.path.is_ident("any") {
                !operands.is_empty() && operands.iter().all(cfg_predicate_requires_test)
            } else {
                false
            }
        }
        Meta::NameValue(_) => false,
    }
}

fn attribute_tokens(attribute: &Attribute) -> TokenStream {
    if let Meta::List(list) = &attribute.meta {
        list.tokens.clone()
    } else {
        TokenStream::new()
    }
}

fn tokens_contain_ident(tokens: &TokenStream, expected: &str) -> bool {
    tokens.clone().into_iter().any(|tree| match tree {
        TokenTree::Ident(ident) => ident == expected,
        TokenTree::Group(group) => tokens_contain_ident(&group.stream(), expected),
        TokenTree::Punct(_) | TokenTree::Literal(_) => false,
    })
}

fn is_punct(tree: &TokenTree, expected: char) -> bool {
    matches!(tree, TokenTree::Punct(punct) if punct.as_char() == expected)
}
