//! `#[effect_test]`: a test whose body is the effect it runs.

use proc_macro2::TokenStream;
use quote::quote;
use syn::{Error, ItemFn, ReturnType};

use crate::krate;

pub(crate) fn expand(args: TokenStream, item: TokenStream) -> syn::Result<TokenStream> {
    if !args.is_empty() {
        return Err(Error::new_spanned(args, "`#[effect_test]` takes no arguments"));
    }
    let function: ItemFn = syn::parse2(item)?;
    let signature = &function.sig;
    if !signature.inputs.is_empty() || matches!(signature.output, ReturnType::Default) {
        return Err(Error::new_spanned(
            signature,
            "an `#[effect_test]` function takes no parameters and returns the effect to run",
        ));
    }
    if signature.asyncness.is_some() || !signature.generics.params.is_empty() {
        return Err(Error::new_spanned(
            signature,
            "an `#[effect_test]` function is neither `async` nor generic",
        ));
    }
    let (attributes, visibility, name) = (&function.attrs, &function.vis, &signature.ident);
    let (output, body) = (&signature.output, &function.block);
    let testing = krate::effect_testing();
    Ok(quote! {
        #[test]
        #(#attributes)*
        #visibility fn #name() {
            fn __effect_test() #output #body
            #testing::run_effect_test(__effect_test());
        }
    })
}
