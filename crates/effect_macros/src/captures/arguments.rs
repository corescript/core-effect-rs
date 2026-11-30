//! Captures inside macro calls, whose arguments `syn` leaves as tokens.

use std::collections::HashSet;

use proc_macro2::{Delimiter, Ident, TokenStream, TokenTree};
use syn::parse::{ParseStream, Parser};
use syn::punctuated::Punctuated;
use syn::visit::Visit;
use syn::{Expr, ExprLit, Lit, LitStr, Macro, Pat, Token};

use super::{Scan, bare_name};
use crate::{body, yields};

impl Scan {
    /// Visits the arguments of `mac` as a nested body, a `matches!` pattern, expressions, or,
    /// failing those, tokens.
    pub(super) fn visit_macro_call(&mut self, mac: &Macro) {
        let name = mac.path.segments.last().map(|segment| segment.ident.to_string());
        let parsed = match name.as_deref() {
            Some(name) if yields::BODY_MACROS.contains(&name) => body::parse(mac.tokens.clone())
                .map(|nested| self.visit_stmts(&nested.stmts))
                .is_ok(),
            Some("matches") => self.visit_matches(mac.tokens.clone()).is_ok(),
            _ => mac
                .parse_body_with(Punctuated::<Expr, Token![,]>::parse_terminated)
                .map(|arguments| self.visit_macro_arguments(&arguments))
                .is_ok(),
        };
        if !parsed {
            self.scan_tokens(mac.tokens.clone());
        }
    }

    /// `matches!(value, Pattern if guard)`: the pattern binds names for its guard.
    fn visit_matches(&mut self, tokens: TokenStream) -> syn::Result<()> {
        let split = |input: ParseStream<'_>| {
            let value: Expr = input.parse()?;
            input.parse::<Token![,]>()?;
            let pattern = Pat::parse_multi_with_leading_vert(input)?;
            let guard = match input.parse::<Option<Token![if]>>()? {
                Some(_) => Some(input.parse::<Expr>()?),
                None => None,
            };
            input.parse::<Option<Token![,]>>()?;
            Ok((value, pattern, guard))
        };
        let (value, pattern, guard) = split.parse2(tokens)?;
        self.visit_expr(&value);
        self.scoped(|scan| {
            scan.bind(&pattern);
            scan.visit_guards(&pattern);
            if let Some(guard) = &guard {
                scan.visit_expr(guard);
            }
        });
        Ok(())
    }

    fn visit_macro_arguments(&mut self, arguments: &Punctuated<Expr, Token![,]>) {
        // A named format argument, `format!("{x}", x = value)`, binds `x` for the string.
        let named: HashSet<String> = arguments
            .iter()
            .filter_map(|argument| match argument {
                Expr::Assign(assign) => bare_name(&assign.left).map(Ident::to_string),
                _ => None,
            })
            .collect();
        for argument in arguments {
            match argument {
                Expr::Lit(ExprLit { lit: Lit::Str(text), .. }) => {
                    self.use_format_names(text, &named);
                }
                Expr::Assign(assign) if bare_name(&assign.left).is_some() => {
                    self.visit_expr(&assign.right);
                }
                other => self.visit_expr(other),
            }
        }
    }

    fn use_format_names(&mut self, text: &LitStr, named: &HashSet<String>) {
        for name in format_names(&text.value()) {
            if let Ok(mut ident) = syn::parse_str::<Ident>(&name)
                && !named.contains(&name)
            {
                ident.set_span(text.span());
                self.use_name(&ident);
            }
        }
    }

    /// The fallback for arguments that are not expressions: every lowercase name in a value
    /// position — not a field, method, path segment, callee, macro, or label.
    fn scan_tokens(&mut self, tokens: TokenStream) {
        let tokens: Vec<TokenTree> = tokens.into_iter().collect();
        for (index, token) in tokens.iter().enumerate() {
            match token {
                TokenTree::Group(group) => self.scan_tokens(group.stream()),
                TokenTree::Literal(literal) => {
                    let literal = TokenStream::from(TokenTree::from(literal.clone()));
                    if let Ok(text) = syn::parse2::<LitStr>(literal) {
                        self.use_format_names(&text, &HashSet::new());
                    }
                }
                TokenTree::Ident(ident) if is_value_position(&tokens, index) => {
                    self.use_name(ident);
                }
                _ => {}
            }
        }
    }
}

/// The names of the implicit arguments of a format string: `x` in `"{x}"` and `"{x:?}"`.
fn format_names(text: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '{' {
            continue;
        }
        if chars.next_if_eq(&'{').is_some() {
            continue;
        }
        let mut name = String::new();
        while let Some(c) = chars.next_if(|c| c.is_alphanumeric() || *c == '_') {
            name.push(c);
        }
        let starts_like_a_name = name.chars().next().is_some_and(|c| !c.is_ascii_digit());
        if starts_like_a_name && matches!(chars.peek(), Some('}' | ':')) {
            names.push(name);
        }
    }
    names
}

/// Whether the name at `index` is used as a value, judged from its neighbouring tokens.
fn is_value_position(tokens: &[TokenTree], index: usize) -> bool {
    let punct = |offset: isize| {
        index.checked_add_signed(offset).and_then(|at| match tokens.get(at) {
            Some(TokenTree::Punct(punct)) => Some(punct.as_char()),
            _ => None,
        })
    };
    let field_or_method = punct(-1) == Some('.') && punct(-2) != Some('.');
    let path_tail = punct(-1) == Some(':') && punct(-2) == Some(':');
    let lifetime = punct(-1) == Some('\'');
    let macro_name = punct(1) == Some('!') && punct(2) != Some('=');
    let path_head_or_field_name = punct(1) == Some(':');
    let callee = matches!(
        tokens.get(index + 1),
        Some(TokenTree::Group(group)) if group.delimiter() == Delimiter::Parenthesis
    );
    !(field_or_method || path_tail || lifetime || macro_name || path_head_or_field_name || callee)
}

#[cfg(test)]
mod tests {
    use quote::quote;

    use super::super::tests::captures;
    use super::*;

    #[test]
    fn format_strings_capture_their_implicit_arguments() {
        assert_eq!(format_names("{a} {b:?} {{c}} {0} {} {d:>8}"), ["a", "b", "d"]);
        let body = quote!(println!("{id} {other}", id = ident_value); Ok(()));
        assert_eq!(captures(body), ["other", "ident_value"]);
    }

    #[test]
    fn nested_bodies_capture_from_the_body_around_them() {
        let body = quote! {
            let inner = effect! { "span", let local = 1; Ok(format!("{local} {outer:?}")) };
            Ok(vec![inner, first])
        };
        assert_eq!(captures(body), ["outer", "first"]);
    }

    #[test]
    fn matches_patterns_bind_names_for_their_guards() {
        let body = quote!(assert!(matches!(state, Some(count) if count > limit)););
        assert_eq!(captures(body), ["state", "limit"]);
    }

    #[test]
    fn unparsable_macro_arguments_are_scanned_for_values() {
        let body = quote!(custom!(key: value, call(arg), x.y, path::to, 'label, other));
        assert_eq!(captures(body), ["value", "arg", "x", "other"]);
    }
}
