//! How generated code names `effect_std` and `effect_testing`.

use proc_macro_crate::{FoundCrate, crate_name};
use proc_macro2::{Ident, Span, TokenStream, TokenTree};
use quote::quote;
use syn::Error;

/// The path to `effect_std` in the crate being compiled, for the attribute macros.
///
/// Function-like macros receive `$crate` from their `effect_std` wrapper instead; attributes
/// cannot be wrapped, so they read the crate's manifest. A crate that depends on `effect_std`,
/// or is `effect_std` (its tests and doctests), names it `::effect_std`; one that depends only
/// on the facade names it `::core_effect::std`.
pub(crate) fn effect_std() -> TokenStream {
    resolve(Crate::EFFECT_STD)
}

/// The path to `effect_testing` in the crate being compiled, for `#[effect_test]`: `::effect_testing`
/// for a crate that depends on it, or `::core_effect::testing` for one that depends only on the
/// facade with its `testing` feature.
pub(crate) fn effect_testing() -> TokenStream {
    resolve(Crate::EFFECT_TESTING)
}

/// A crate generated code names, and the module the `core_effect` facade re-exports it as.
#[derive(Clone, Copy)]
struct Crate {
    name: &'static str,
    facade_module: &'static str,
}

impl Crate {
    const EFFECT_STD: Self = Self { name: "effect_std", facade_module: "std" };
    const EFFECT_TESTING: Self = Self { name: "effect_testing", facade_module: "testing" };
}

fn resolve(target: Crate) -> TokenStream {
    path_for(target, crate_name(target.name).ok(), crate_name("core_effect").ok())
}

fn path_for(
    target: Crate,
    direct: Option<FoundCrate>,
    core_effect: Option<FoundCrate>,
) -> TokenStream {
    if let Some(found) = direct {
        return root(&found, target.name);
    }
    let fallback = Ident::new(target.name, Span::call_site());
    let Some(found) = core_effect else {
        return quote!(::#fallback);
    };
    let (facade, module) =
        (root(&found, "core_effect"), Ident::new(target.facade_module, Span::call_site()));
    quote!(#facade::#module)
}

fn root(found: &FoundCrate, own_name: &str) -> TokenStream {
    let name = match found {
        FoundCrate::Itself => own_name,
        FoundCrate::Name(name) => name,
    };
    let ident = Ident::new(name, Span::call_site());
    quote!(::#ident)
}

/// Splits the `$crate;` a function-like macro's `effect_std` wrapper passes before its input.
pub(crate) fn split(input: TokenStream) -> syn::Result<(TokenStream, TokenStream)> {
    let mut tokens = input.into_iter();
    let mut krate = TokenStream::new();
    for token in tokens.by_ref() {
        match token {
            TokenTree::Punct(punct) if punct.as_char() == ';' => {
                return Ok((krate, tokens.collect()));
            }
            other => krate.extend([other]),
        }
    }
    Err(Error::new(Span::call_site(), "invoke this macro through its `effect_std` wrapper"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(effect_std: Option<FoundCrate>, core_effect: Option<FoundCrate>) -> String {
        path_for(Crate::EFFECT_STD, effect_std, core_effect).to_string().replace(' ', "")
    }

    #[test]
    fn effect_testing_resolves_directly_or_through_the_facade_testing_module() {
        let testing = |direct, facade| {
            path_for(Crate::EFFECT_TESTING, direct, facade).to_string().replace(' ', "")
        };
        assert_eq!(testing(Some(FoundCrate::Itself), None), "::effect_testing");
        assert_eq!(testing(None, Some(FoundCrate::Itself)), "::core_effect::testing");
        assert_eq!(testing(None, None), "::effect_testing");
    }

    #[test]
    fn a_direct_dependency_on_effect_std_wins() {
        let renamed = || Some(FoundCrate::Name(String::from("effects")));
        assert_eq!(path(Some(FoundCrate::Itself), None), "::effect_std");
        assert_eq!(path(renamed(), Some(FoundCrate::Itself)), "::effects");
    }

    #[test]
    fn crates_depending_only_on_the_facade_go_through_it() {
        let renamed = Some(FoundCrate::Name(String::from("effect")));
        assert_eq!(path(None, renamed), "::effect::std");
        assert_eq!(path(None, Some(FoundCrate::Itself)), "::core_effect::std");
    }

    #[test]
    fn without_either_dependency_the_path_names_effect_std() {
        assert_eq!(path(None, None), "::effect_std");
    }
}
