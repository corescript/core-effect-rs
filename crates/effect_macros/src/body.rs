//! Effect bodies: `effect!`, `scoped!`, and `scoped_effect!`, and the generator code they share
//! with `#[effect_fn]`.

use proc_macro2::{Ident, Span, TokenStream, TokenTree};
use quote::quote;
use syn::parse::{ParseStream, Parser};
use syn::{Block, Error, LitStr, Stmt, Token};

use crate::captures;
use crate::krate;
use crate::yields::Lowering;

/// What a body builds.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// An `Effect`, from `effect!` or a function returning one.
    Effect,
    /// An `Effect` that runs a scoped body in its own scope, from `scoped!`.
    Scoped,
    /// A `ScopedEffect`, from `scoped_effect!` or a function returning one.
    ScopedEffect,
}

/// A body: an optional span name, then statements ending in a `Result`.
pub(crate) struct Body {
    pub(crate) span_name: Option<LitStr>,
    pub(crate) tokens: TokenStream,
    pub(crate) stmts: Vec<Stmt>,
}

/// Parses `"span_name", statements` or just `statements`.
pub(crate) fn parse(tokens: TokenStream) -> syn::Result<Body> {
    let split = |input: ParseStream<'_>| {
        let span_name = if input.peek(LitStr) && input.peek2(Token![,]) {
            let name = input.parse()?;
            input.parse::<Token![,]>()?;
            Some(name)
        } else {
            None
        };
        Ok((span_name, input.parse::<TokenStream>()?))
    };
    let (span_name, tokens) = split.parse2(tokens)?;
    let stmts = Block::parse_within.parse2(tokens.clone())?;
    Ok(Body { span_name, tokens, stmts })
}

/// How a run rebinds a captured variable to its own clone.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Rebinding {
    Immutable,
    Mutable,
    /// Mutable, without a warning when the body does not mutate it.
    MaybeMutated,
}

/// A variable the body captures.
pub(crate) struct Capture {
    pub(crate) ident: Ident,
    pub(crate) rebinding: Rebinding,
}

impl Capture {
    fn rebind(&self) -> TokenStream {
        let ident = &self.ident;
        let clone = quote!(::core::clone::Clone::clone(&#ident));
        match self.rebinding {
            Rebinding::Immutable => quote!(let #ident = #clone;),
            Rebinding::Mutable => quote!(let mut #ident = #clone;),
            Rebinding::MaybeMutated => quote!(#[allow(unused_mut)] let mut #ident = #clone;),
        }
    }
}

/// Expands `$crate; kind; body` from the `effect!`, `scoped!`, and `scoped_effect!` wrappers.
pub(crate) fn expand_macro(input: TokenStream) -> syn::Result<TokenStream> {
    let (krate, rest) = krate::split(input)?;
    let (kind, body) = split_kind(rest)?;
    let body = parse(body)?;
    let captured = captures::free_variables(&body.stmts);
    if let Some(span) = captured.self_use {
        return Err(Error::new(
            span,
            "an effect body cannot capture `self`: bind what it needs to a local first, such as \
             `let store = self.store.clone();`",
        ));
    }
    let captures: Vec<Capture> = captured
        .names
        .into_iter()
        .map(|ident| Capture { ident, rebinding: Rebinding::MaybeMutated })
        .collect();
    let keep_originals = captures.iter().map(|capture| {
        let ident = &capture.ident;
        quote!(let #ident = ::core::clone::Clone::clone(&#ident);)
    });
    let effect = generator(&krate, kind, body.tokens, &captures);
    let effect = with_span(&krate, kind, effect, body.span_name.as_ref());
    Ok(quote!({ #(#keep_originals)* #effect }))
}

fn split_kind(input: TokenStream) -> syn::Result<(Kind, TokenStream)> {
    let mut tokens = input.into_iter();
    let kind = match (tokens.next(), tokens.next()) {
        (Some(TokenTree::Ident(kind)), Some(TokenTree::Punct(semi))) if semi.as_char() == ';' => {
            match kind.to_string().as_str() {
                "effect" => Some(Kind::Effect),
                "scoped" => Some(Kind::Scoped),
                "scoped_effect" => Some(Kind::ScopedEffect),
                _ => None,
            }
        }
        _ => None,
    };
    let kind = kind.ok_or_else(|| {
        Error::new(Span::call_site(), "invoke this macro through its `effect_std` wrapper")
    })?;
    Ok((kind, tokens.collect()))
}

/// The generator whose body is `tokens`, rebinding `captures` at the start of every run.
pub(crate) fn generator(
    krate: &TokenStream,
    kind: Kind,
    tokens: TokenStream,
    captures: &[Capture],
) -> TokenStream {
    let yielder = Ident::new("__effect_yielder", Span::mixed_site());
    let lowering = Lowering { krate, yielder: &yielder, scoped: kind != Kind::Effect };
    let body = lowering.rewrite(tokens);
    let rebinds = captures.iter().map(Capture::rebind);
    let constructor = match kind {
        Kind::Effect => quote!(#krate::Effect::generator),
        Kind::Scoped | Kind::ScopedEffect => quote!(#krate::ScopedEffect::generator),
    };
    let generator = quote! {
        #constructor(move |#yielder| {
            #(#rebinds)*
            async move { #body }
        })
    };
    match kind {
        Kind::Scoped => quote!(#krate::Effect::scoped(#generator)),
        Kind::Effect | Kind::ScopedEffect => generator,
    }
}

/// `effect`, run inside the span `span_name` when there is one.
pub(crate) fn with_span(
    krate: &TokenStream,
    kind: Kind,
    effect: TokenStream,
    span_name: Option<&LitStr>,
) -> TokenStream {
    match (span_name, kind) {
        (None, _) => effect,
        (Some(name), Kind::ScopedEffect) => {
            quote!(#krate::__private::scoped_with_span(#effect, #name))
        }
        (Some(name), Kind::Effect | Kind::Scoped) => quote!(#effect.with_span(#name)),
    }
}
