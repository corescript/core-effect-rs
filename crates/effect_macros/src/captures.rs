//! Which local variables a body captures: the names it uses as values without binding them.

use std::collections::HashSet;

use proc_macro2::{Ident, Span};
use syn::visit::{self, Visit};
use syn::{
    Arm, Block, Expr, ExprCall, ExprClosure, ExprForLoop, ExprIf, ExprLet, ExprPath, ExprWhile,
    Item, Local, Macro, Pat, PatIdent, Stmt,
};

mod arguments;

/// What a body uses from its surroundings.
pub(crate) struct Captures {
    /// Local variables the body uses without binding them, in order of first use.
    pub(crate) names: Vec<Ident>,
    /// Where the body first uses `self`, which no capture can rebind.
    pub(crate) self_use: Option<Span>,
}

/// The captures of a body made of `stmts`.
pub(crate) fn free_variables(stmts: &[Stmt]) -> Captures {
    let mut scan = Scan::default();
    scan.visit_stmts(stmts);
    Captures { names: scan.free, self_use: scan.self_use }
}

/// Whether `name` is a keyword, which never names a variable.
pub(crate) fn is_keyword(name: &str) -> bool {
    const KEYWORDS: [&str; 51] = [
        "Self", "abstract", "as", "async", "await", "become", "box", "break", "const", "continue",
        "crate", "do", "dyn", "else", "enum", "extern", "false", "final", "fn", "for", "gen", "if",
        "impl", "in", "let", "loop", "macro", "match", "mod", "move", "mut", "override", "priv",
        "pub", "ref", "return", "self", "static", "struct", "super", "trait", "true", "try",
        "type", "typeof", "unsafe", "unsized", "use", "virtual", "where", "while",
    ];
    KEYWORDS.contains(&name) || name == "yield"
}

/// Whether `name` can be a local variable: lowercase or `_`-prefixed, not a keyword, and not a
/// primitive type, which macro arguments name in lowercase.
fn is_local_name(name: &str) -> bool {
    const PRIMITIVES: [&str; 19] = [
        "bool", "char", "str", "u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32",
        "i64", "i128", "isize", "f16", "f32", "f64", "f128",
    ];
    name.chars().next().is_some_and(|first| first == '_' || first.is_lowercase())
        && name != "_"
        && !is_keyword(name)
        && !PRIMITIVES.contains(&name)
}

#[derive(Default)]
struct Scan {
    scopes: Vec<HashSet<String>>,
    free: Vec<Ident>,
    seen: HashSet<String>,
    self_use: Option<Span>,
}

impl Scan {
    fn scoped(&mut self, f: impl FnOnce(&mut Self)) {
        self.scopes.push(HashSet::new());
        f(self);
        self.scopes.pop();
    }

    fn visit_stmts(&mut self, stmts: &[Stmt]) {
        self.scoped(|scan| stmts.iter().for_each(|stmt| scan.visit_stmt(stmt)));
    }

    fn bind(&mut self, pat: &Pat) {
        let mut binder = Binder::default();
        binder.visit_pat(pat);
        self.bind_names(binder.names);
    }

    fn bind_names(&mut self, names: impl IntoIterator<Item = String>) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.extend(names);
        }
    }

    fn use_name(&mut self, ident: &Ident) {
        let name = ident.to_string();
        if name == "self" {
            self.self_use.get_or_insert(ident.span());
            return;
        }
        if !is_local_name(&name)
            || self.scopes.iter().any(|scope| scope.contains(&name))
            || !self.seen.insert(name)
        {
            return;
        }
        self.free.push(ident.clone());
    }

    /// Visits the guards of a match arm's pattern, after its bindings are in scope.
    fn visit_guards(&mut self, pat: &Pat) {
        match pat {
            Pat::Guard(guarded) => {
                self.visit_guards(&guarded.pat);
                self.visit_expr(&guarded.guard);
            }
            Pat::Paren(paren) => self.visit_guards(&paren.pat),
            Pat::Or(or) => or.cases.iter().for_each(|case| self.visit_guards(case)),
            _ => {}
        }
    }
}

impl<'ast> Visit<'ast> for Scan {
    fn visit_block(&mut self, block: &'ast Block) {
        self.visit_stmts(&block.stmts);
    }

    fn visit_local(&mut self, local: &'ast Local) {
        if let Some(init) = &local.init {
            self.visit_expr(&init.expr);
            if let Some((_, diverge)) = &init.diverge {
                self.visit_expr(diverge);
            }
        }
        self.bind(&local.pat);
    }

    fn visit_expr_closure(&mut self, closure: &'ast ExprClosure) {
        self.scoped(|scan| {
            closure.inputs.iter().for_each(|input| scan.bind(input));
            scan.visit_expr(&closure.body);
        });
    }

    fn visit_arm(&mut self, arm: &'ast Arm) {
        self.scoped(|scan| {
            scan.bind(&arm.pat);
            scan.visit_guards(&arm.pat);
            scan.visit_expr(&arm.body);
        });
    }

    fn visit_expr_if(&mut self, expr: &'ast ExprIf) {
        self.scoped(|scan| {
            scan.visit_expr(&expr.cond);
            scan.visit_block(&expr.then_branch);
        });
        if let Some((_, otherwise)) = &expr.else_branch {
            self.visit_expr(otherwise);
        }
    }

    fn visit_expr_while(&mut self, expr: &'ast ExprWhile) {
        self.scoped(|scan| {
            scan.visit_expr(&expr.cond);
            scan.visit_block(&expr.body);
        });
    }

    fn visit_expr_let(&mut self, expr: &'ast ExprLet) {
        self.visit_expr(&expr.expr);
        self.bind(&expr.pat);
    }

    fn visit_expr_for_loop(&mut self, expr: &'ast ExprForLoop) {
        self.visit_expr(&expr.expr);
        self.scoped(|scan| {
            scan.bind(&expr.pat);
            scan.visit_block(&expr.body);
        });
    }

    /// Items cannot capture locals; their names shadow captures for the rest of the block.
    fn visit_item(&mut self, item: &'ast Item) {
        let name = match item {
            Item::Fn(function) => &function.sig.ident,
            Item::Const(constant) => &constant.ident,
            Item::Static(stat) => &stat.ident,
            _ => return,
        };
        self.bind_names([name.to_string()]);
    }

    fn visit_expr_path(&mut self, expr: &'ast ExprPath) {
        if let Some(name) = bare_path_name(expr) {
            self.use_name(name);
        }
    }

    /// A bare callee, `helper(x)`, is taken to be a function, not a captured closure.
    fn visit_expr_call(&mut self, call: &'ast ExprCall) {
        if bare_name(&call.func).is_none() {
            self.visit_expr(&call.func);
        }
        call.args.iter().for_each(|argument| self.visit_expr(argument));
    }

    fn visit_macro(&mut self, mac: &'ast Macro) {
        self.visit_macro_call(mac);
    }
}

/// Collects the names a pattern binds.
#[derive(Default)]
struct Binder {
    names: Vec<String>,
}

impl<'ast> Visit<'ast> for Binder {
    fn visit_pat_ident(&mut self, pat: &'ast PatIdent) {
        self.names.push(pat.ident.to_string());
        visit::visit_pat_ident(self, pat);
    }
}

fn bare_path_name(expr: &ExprPath) -> Option<&Ident> {
    let path = &expr.path;
    match (expr.qself.as_ref(), path.leading_colon, path.segments.first()) {
        (None, None, Some(segment)) if path.segments.len() == 1 && segment.arguments.is_none() => {
            Some(&segment.ident)
        }
        _ => None,
    }
}

fn bare_name(expr: &Expr) -> Option<&Ident> {
    match expr {
        Expr::Path(path) => bare_path_name(path),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use proc_macro2::TokenStream;
    use quote::quote;
    use syn::parse::Parser;

    use super::*;

    pub(super) fn captures(body: TokenStream) -> Vec<String> {
        let stmts = Block::parse_within.parse2(body).unwrap_or_default();
        free_variables(&stmts).names.iter().map(Ident::to_string).collect()
    }

    #[test]
    fn values_used_without_binding_are_captured_once_in_order() {
        let body = quote!(let total = price * count; record(&log, total + price); Ok(total));
        assert_eq!(captures(body), ["price", "count", "log"]);
    }

    #[test]
    fn patterns_closures_and_loops_bind_their_names() {
        let body = quote! {
            let (a, b) = pair;
            if let Some(found) = lookup { use_it(found) }
            match value { Some(inner) if inner > limit => inner, other => other.unwrap_or(a + b) };
            for item in items { total += item }
            items.iter().map(|x| x + offset);
        };
        assert_eq!(
            captures(body),
            ["pair", "lookup", "value", "limit", "items", "total", "offset"]
        );
    }

    #[test]
    fn a_name_used_before_it_is_shadowed_is_captured() {
        assert_eq!(captures(quote!(let n = n + 1; Ok(n))), ["n"]);
    }

    #[test]
    fn paths_fields_methods_callees_and_constants_are_not_captured() {
        let body = quote!(let x = a::b(c.d.e(), Self::new(), MAX, helper(z), u32::MAX, None););
        assert_eq!(captures(body), ["c", "z"]);
    }

    #[test]
    fn using_self_is_reported() {
        let stmts = Block::parse_within.parse2(quote!(Ok(self.name))).unwrap_or_default();
        assert!(free_variables(&stmts).self_use.is_some());
    }
}
