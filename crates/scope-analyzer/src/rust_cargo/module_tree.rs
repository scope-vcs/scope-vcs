use crate::{
    model::{EdgeKind, EdgePrecision},
    paths,
};
use proc_macro2::{Spacing, TokenStream, TokenTree};
use syn::{
    Attribute, Expr, ExprLit, ExprMacro, ItemExternCrate, ItemMod, ItemUse, Lit, Macro, Meta,
    Token, UseTree, parse::Parser, punctuated::Punctuated, visit::Visit,
};

const INCLUDE_MACROS: &[&str] = &["include", "include_str", "include_bytes"];
const MANIFEST_DIR_VARIABLE: &str = "CARGO_MANIFEST_DIR";

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) enum ModuleTarget {
    Explicit(String),
    Named { directory: String, name: String },
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) struct CrateReference {
    pub(crate) name: String,
    pub(crate) kind: EdgeKind,
    pub(crate) precision: EdgePrecision,
}

#[derive(Debug, Default, Eq, PartialEq)]
pub(crate) struct SourceFindings {
    pub(crate) modules: Vec<ModuleTarget>,
    pub(crate) includes: Vec<String>,
    pub(crate) crate_references: Vec<CrateReference>,
    pub(crate) gaps: Vec<String>,
}

pub(crate) struct SourceContext<'a> {
    pub(crate) file: &'a str,
    pub(crate) module_directory: &'a str,
    pub(crate) package_directory: &'a str,
}

pub(crate) fn analyze_source(
    source: &str,
    context: &SourceContext<'_>,
) -> Result<SourceFindings, String> {
    let file = syn::parse_file(source).map_err(|error| format!("Rust syntax error: {error}"))?;
    let mut collector = Collector {
        context,
        inline_directories: Vec::new(),
        findings: SourceFindings::default(),
    };
    collector.visit_file(&file);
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

struct Collector<'a> {
    context: &'a SourceContext<'a>,
    inline_directories: Vec<String>,
    findings: SourceFindings,
}

impl Collector<'_> {
    fn lookup_directory(&self) -> &str {
        self.inline_directories
            .last()
            .map_or(self.context.module_directory, String::as_str)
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

    fn include(&mut self, name: &str, tokens: TokenStream) {
        let file_directory = paths::parent(self.context.file).to_owned();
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
        self.findings.includes.extend(resolved);
    }

    fn crate_reference(&mut self, name: &str, kind: EdgeKind, precision: EdgePrecision) {
        let name = name.strip_prefix("r#").unwrap_or(name);
        if matches!(name, "crate" | "self" | "super" | "Self") {
            return;
        }
        self.findings.crate_references.push(CrateReference {
            name: name.to_owned(),
            kind,
            precision,
        });
    }

    fn scan_macro_tokens(&mut self, tokens: TokenStream) {
        let trees: Vec<TokenTree> = tokens.into_iter().collect();
        for (index, tree) in trees.iter().enumerate() {
            match tree {
                TokenTree::Group(group) => self.scan_macro_tokens(group.stream()),
                TokenTree::Ident(ident) => self.scan_macro_ident(&trees, index, &ident.to_string()),
                TokenTree::Punct(_) | TokenTree::Literal(_) => {}
            }
        }
    }

    fn scan_macro_ident(&mut self, trees: &[TokenTree], index: usize, ident: &str) {
        let previous_is_path = index > 0 && is_punct(&trees[index - 1], ':');
        if INCLUDE_MACROS.contains(&ident)
            && trees.get(index + 1).is_some_and(|tree| is_punct(tree, '!'))
            && !previous_is_path
        {
            if let Some(TokenTree::Group(group)) = trees.get(index + 2) {
                self.include(ident, group.stream());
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

impl<'ast> Visit<'ast> for Collector<'_> {
    fn visit_item_mod(&mut self, node: &'ast ItemMod) {
        let name = node.ident.to_string();
        let name = name.strip_prefix("r#").unwrap_or(&name).to_owned();
        let explicit = self.path_attribute(&node.attrs, &name);
        if node.content.is_some() {
            let base = self.lookup_directory().to_owned();
            let directory = match explicit {
                Some(path) => self.join_or_gap(&base, &path, "Inline module"),
                None => paths::join(&base, &name),
            };
            self.inline_directories.push(directory.unwrap_or_default());
            syn::visit::visit_item_mod(self, node);
            self.inline_directories.pop();
            return;
        }
        let target = match explicit {
            Some(path) => {
                let base = if self.inline_directories.is_empty() {
                    paths::parent(self.context.file).to_owned()
                } else {
                    self.lookup_directory().to_owned()
                };
                self.join_or_gap(&base, &path, "Module")
                    .map(ModuleTarget::Explicit)
            }
            None => Some(ModuleTarget::Named {
                directory: self.lookup_directory().to_owned(),
                name,
            }),
        };
        self.findings.modules.extend(target);
        syn::visit::visit_item_mod(self, node);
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
            self.include(&name, node.tokens.clone());
        } else {
            self.scan_macro_tokens(node.tokens.clone());
        }
        syn::visit::visit_macro(self, node);
    }

    fn visit_item_use(&mut self, node: &'ast ItemUse) {
        self.use_tree(&node.tree, node.leading_colon.is_some());
        syn::visit::visit_item_use(self, node);
    }

    fn visit_item_extern_crate(&mut self, node: &'ast ItemExternCrate) {
        self.crate_reference(
            &node.ident.to_string(),
            EdgeKind::ExternCrate,
            EdgePrecision::Confirmed,
        );
        syn::visit::visit_item_extern_crate(self, node);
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
