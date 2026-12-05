//! Lowering `yield_!` in a body: a token-level rewrite, so it also reaches the arguments of
//! other macros (`vec![yield_!(a), yield_!(b)]`), which `syn` leaves unparsed.

use proc_macro2::{Group, Ident, Span, TokenStream, TokenTree};
use quote::quote_spanned;
use syn::{Error, Type};

/// The macros whose bodies lower their own `yield_!`s, against their own yielder.
pub(crate) const BODY_MACROS: [&str; 3] = ["effect", "scoped", "scoped_effect"];

/// Rewrites the `yield_!`s of one body to yields through `yielder`, whose `run` decides which
/// effects the body can yield.
pub(crate) struct Lowering<'a> {
    pub(crate) yielder: &'a Ident,
}

impl Lowering<'_> {
    /// `tokens` with every `yield_!` outside nested bodies lowered.
    pub(crate) fn rewrite(&self, tokens: TokenStream) -> TokenStream {
        let tokens: Vec<TokenTree> = tokens.into_iter().collect();
        let mut out: Vec<TokenTree> = Vec::with_capacity(tokens.len());
        let mut index = 0;
        while index < tokens.len() {
            if let Some((name, group)) = macro_call(&tokens, index) {
                if name == "yield_" {
                    strip_path(&mut out);
                    out.extend(self.lower(group));
                    index += 3;
                    continue;
                }
                if BODY_MACROS.contains(&name.as_str()) {
                    out.extend(tokens[index..index + 3].iter().cloned());
                    index += 3;
                    continue;
                }
            }
            out.push(match &tokens[index] {
                TokenTree::Group(group) => regroup(group, self.rewrite(group.stream())),
                other => other.clone(),
            });
            index += 1;
        }
        out.into_iter().collect()
    }

    fn lower(&self, group: &Group) -> TokenStream {
        let argument = self.rewrite(group.stream());
        let span = Span::mixed_site().located_at(group.span());
        let yielder = self.yielder;
        if argument.is_empty() {
            return Error::new(group.span(), "`yield_!` takes an effect or a service type")
                .into_compile_error();
        }
        if is_service_type(&argument) {
            quote_spanned!(span=> #yielder.service::<#argument>().await)
        } else {
            quote_spanned!(span=> #yielder.run(#argument).await)
        }
    }
}

/// The name and arguments of the macro call `name!(…)` starting at `index`.
pub(crate) fn macro_call(tokens: &[TokenTree], index: usize) -> Option<(String, &Group)> {
    match (tokens.get(index), tokens.get(index + 1), tokens.get(index + 2)) {
        (
            Some(TokenTree::Ident(name)),
            Some(TokenTree::Punct(bang)),
            Some(TokenTree::Group(group)),
        ) if bang.as_char() == '!' => Some((name.to_string(), group)),
        _ => None,
    }
}

/// Whether a `yield_!` argument names a service: a trait object, `dyn CartStore`, which no
/// expression starts like, or a path ending in an UpperCamelCase name.
fn is_service_type(argument: &TokenStream) -> bool {
    match syn::parse2::<Type>(argument.clone()) {
        Ok(Type::TraitObject(object)) => object.dyn_token.is_some(),
        Ok(Type::Path(path)) => {
            path.qself.is_none()
                && path.path.segments.last().is_some_and(|last| is_upper_camel(&last.ident))
        }
        _ => false,
    }
}

/// `Store`, `S`, and `Self`, but not `CONSTANT` or `MAX_RETRIES`.
fn is_upper_camel(ident: &Ident) -> bool {
    let name = ident.to_string();
    let mut chars = name.chars();
    chars.next().is_some_and(char::is_uppercase)
        && (name.len() == 1 || name.chars().any(char::is_lowercase))
}

/// Drops the path before `yield_` (`effect_std::`, `::core_effect::`) already copied to `out`.
fn strip_path(out: &mut Vec<TokenTree>) {
    while ends_with_path_separator(out) {
        out.truncate(out.len() - 2);
        if let Some(TokenTree::Ident(segment)) = out.last()
            && is_path_segment(segment)
        {
            out.pop();
        }
    }
}

fn ends_with_path_separator(out: &[TokenTree]) -> bool {
    match out {
        [.., TokenTree::Punct(first), TokenTree::Punct(second)] => {
            first.as_char() == ':' && second.as_char() == ':'
        }
        _ => false,
    }
}

/// Keywords that can precede a path (`return ::a::b`) are not segments of it.
fn is_path_segment(ident: &Ident) -> bool {
    let name = ident.to_string();
    !crate::captures::is_keyword(&name) || matches!(name.as_str(), "crate" | "self" | "super")
}

fn regroup(group: &Group, stream: TokenStream) -> TokenTree {
    let mut regrouped = Group::new(group.delimiter(), stream);
    regrouped.set_span(group.span());
    TokenTree::Group(regrouped)
}

#[cfg(test)]
mod tests {
    use quote::quote;

    use super::*;

    fn lowered(body: TokenStream) -> String {
        let yielder = Ident::new("y", Span::call_site());
        Lowering { yielder: &yielder }.rewrite(body).to_string()
    }

    #[test]
    fn effects_run_and_service_types_read_the_environment() {
        let body = quote!(let a = yield_!(load(1)); let s = yield_!(shop::CartStore););
        let expected =
            quote!(let a = y.run(load(1)).await; let s = y.service::<shop::CartStore>().await;);
        assert_eq!(lowered(body), expected.to_string());
    }

    #[test]
    fn constants_and_calls_are_effects_not_services() {
        for argument in [quote!(RETRIES), quote!(Logger::info("x")), quote!(Effect::unit())] {
            let lowered = lowered(quote!(yield_!(#argument)));
            assert_eq!(lowered, quote!(y.run(#argument).await).to_string());
        }
    }

    #[test]
    fn trait_objects_name_services() {
        let body = quote!(let s = yield_!(dyn shop::CartStore); let c = yield_!(dyn Clock););
        let expected = quote!(
            let s = y.service::<dyn shop::CartStore>().await;
            let c = y.service::<dyn Clock>().await;
        );
        assert_eq!(lowered(body), expected.to_string());
    }

    #[test]
    fn yields_inside_other_macros_and_qualified_paths_are_lowered() {
        let body = quote!(vec![effect_std::yield_!(a), ::core_effect::yield_!(b)]);
        assert_eq!(lowered(body), quote!(vec![y.run(a).await, y.run(b).await]).to_string());
    }

    #[test]
    fn nested_bodies_keep_their_own_yields() {
        let body = quote!(let inner = effect! { yield_!(a) }; return ::x::yield_!(b););
        let expected = quote!(let inner = effect! { yield_!(a) }; return y.run(b).await;);
        assert_eq!(lowered(body), expected.to_string());
    }
}
