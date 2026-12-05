//! `#[effect_fn]`: a function whose body is the body of the effect it returns.

use std::collections::HashMap;

use proc_macro2::{Group, Ident, Span, TokenStream, TokenTree};
use quote::{ToTokens, quote};
use syn::parse::{Parse, ParseStream, Parser};
use syn::punctuated::Punctuated;
use syn::{
    Block, Error, FnArg, GenericArgument, ItemFn, LitStr, Pat, PathArguments, ReceiverKind,
    ReturnType, Signature, Stmt, Token, Type, parenthesized, parse_quote,
};

use crate::body::{self, Capture, Kind, Rebinding};
use crate::{captures, krate};

/// The local that stands for `self` inside a method's body.
const SELF_NAME: &str = "__effect_self";

mod kw {
    syn::custom_keyword!(no_span);
    syn::custom_keyword!(requires);
}

/// The span the effect runs in.
enum SpanName {
    /// Named after the function's path.
    Derived,
    /// The name the caller gave.
    Named(LitStr),
    /// No span: `no_span`.
    Omitted,
}

/// `"span_name"` or `no_span`, then `requires(A, B)`, each optional.
struct Args {
    span: SpanName,
    requires: Vec<Type>,
}

impl Parse for Args {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let mut span = SpanName::Derived;
        if input.peek(LitStr) {
            span = SpanName::Named(input.parse()?);
            separator(input)?;
        }
        if let Some(no_span) = input.parse::<Option<kw::no_span>>()? {
            if matches!(span, SpanName::Named(_)) {
                return Err(Error::new(
                    no_span.span,
                    "a named span and `no_span` contradict each other: write \
                     `#[effect_fn(\"span_name\")]` or `#[effect_fn(no_span)]`",
                ));
            }
            span = SpanName::Omitted;
            separator(input)?;
        }
        let mut requires = Vec::new();
        if !input.is_empty() {
            if !input.peek(kw::requires) {
                return Err(input.error("expected `\"span_name\"`, `no_span`, or `requires(…)`"));
            }
            input.parse::<kw::requires>()?;
            let services;
            parenthesized!(services in input);
            requires =
                Punctuated::<Type, Token![,]>::parse_terminated(&services)?.into_iter().collect();
            input.parse::<Option<Token![,]>>()?;
        }
        Ok(Self { span, requires })
    }
}

/// The comma after an argument, unless it is the last.
fn separator(input: ParseStream<'_>) -> syn::Result<()> {
    if !input.is_empty() {
        input.parse::<Token![,]>()?;
    }
    Ok(())
}

impl SpanName {
    /// The expression naming the span of `function`, if it runs in one.
    fn expr(&self, function: &Ident) -> Option<TokenStream> {
        match self {
            Self::Derived => Some(quote! {
                ::core::concat!(::core::module_path!(), "::", ::core::stringify!(#function))
            }),
            Self::Named(name) => Some(name.to_token_stream()),
            Self::Omitted => None,
        }
    }
}

/// How a method receives `self`.
enum Receiver {
    Reference,
    Value { mutable: bool },
}

pub(crate) fn expand(args: TokenStream, item: TokenStream) -> syn::Result<TokenStream> {
    let args: Args = syn::parse2(args)?;
    let mut function: ItemFn = syn::parse2(item)?;
    let krate = krate::effect_std();
    if let Some(asyncness) = &function.sig.asyncness {
        return Err(Error::new_spanned(
            asyncness,
            "an `#[effect_fn]` returns an effect, not a future",
        ));
    }
    let kind = return_kind(&function.sig)?;
    if !args.requires.is_empty() {
        require(&mut function.sig, &args.requires, &krate)?;
    }
    let receiver = receiver(&mut function.sig)?;
    let parameters = take_parameters(&mut function.sig);
    let body = body_tokens(&function.block, receiver.is_some());
    let stmts = Block::parse_within.parse2(body.clone())?;
    let captures = captures_of(&stmts, receiver.as_ref(), &parameters);
    let uses_self = captures.iter().any(|capture| capture.ident == SELF_NAME);
    let receiver_binding = receiver.filter(|_| uses_self).map(|receiver| receiver.binding());
    let effect = body::generator(&krate, kind, body, &captures);
    let effect = body::with_span(&krate, effect, args.span.expr(&function.sig.ident));
    function.block = Box::new(parse_quote!({ #receiver_binding #effect }));
    Ok(function.into_token_stream())
}

impl Receiver {
    /// Binds the local standing for `self`, before the effect is built.
    fn binding(&self) -> TokenStream {
        let local = Ident::new(SELF_NAME, Span::mixed_site());
        match self {
            Self::Reference => quote!(let #local = ::core::clone::Clone::clone(self);),
            Self::Value { .. } => quote!(let #local = self;),
        }
    }

    const fn rebinding(&self) -> Rebinding {
        match self {
            Self::Value { mutable: true } => Rebinding::Mutable,
            Self::Reference | Self::Value { mutable: false } => Rebinding::Immutable,
        }
    }
}

/// The statements of `block`, with `self` renamed in a method.
fn body_tokens(block: &Block, method: bool) -> TokenStream {
    let body = match block.to_token_stream().into_iter().next() {
        Some(TokenTree::Group(block)) => block.stream(),
        _ => TokenStream::new(),
    };
    if method { rename_self(body) } else { body }
}

/// The parameters, and the receiver, that the body uses.
fn captures_of(
    stmts: &[Stmt],
    receiver: Option<&Receiver>,
    parameters: &HashMap<String, Rebinding>,
) -> Vec<Capture> {
    let names = captures::free_variables(stmts).names.into_iter();
    names
        .filter_map(|ident| {
            let name = ident.to_string();
            let rebinding = match receiver {
                Some(receiver) if name == SELF_NAME => receiver.rebinding(),
                _ => *parameters.get(&name)?,
            };
            Some(Capture { ident, rebinding })
        })
        .collect()
}

fn return_kind(sig: &Signature) -> syn::Result<Kind> {
    if let ReturnType::Type(_, ty) = &sig.output
        && let Type::Path(path) = &**ty
        && let Some(last) = path.path.segments.last()
    {
        match last.ident.to_string().as_str() {
            "Effect" => return Ok(Kind::Effect),
            "ScopedEffect" => return Ok(Kind::ScopedEffect),
            _ => {}
        }
    }
    Err(Error::new(sig.ident.span(), "an `#[effect_fn]` returns `Effect<…>` or `ScopedEffect<…>`"))
}

/// Bounds the environment, the return type's third argument, by `Has<S>` for each service.
fn require(sig: &mut Signature, services: &[Type], krate: &TokenStream) -> syn::Result<()> {
    let environment = environment_parameter(&sig.output).ok_or_else(|| {
        Error::new_spanned(
            &sig.output,
            "`requires(…)` bounds the environment, the third argument of the return type: \
             write it as `Effect<A, E, R>`",
        )
    })?;
    let bounds = services.iter().map(|service| quote!(#krate::Has<#service>));
    let declared = sig.generics.type_params().any(|param| param.ident == environment);
    if declared {
        sig.generics.make_where_clause().predicates.push(parse_quote!(#environment: #(#bounds)+*));
    } else {
        sig.generics.params.push(parse_quote!(#environment: #(#bounds)+*));
    }
    Ok(())
}

fn environment_parameter(output: &ReturnType) -> Option<Ident> {
    let ReturnType::Type(_, ty) = output else { return None };
    let Type::Path(path) = &**ty else { return None };
    let PathArguments::AngleBracketed(arguments) = &path.path.segments.last()?.arguments else {
        return None;
    };
    match arguments.args.iter().nth(2)? {
        GenericArgument::Type(Type::Path(environment)) if environment.qself.is_none() => {
            environment.path.get_ident().cloned()
        }
        _ => None,
    }
}

fn receiver(sig: &mut Signature) -> syn::Result<Option<Receiver>> {
    let Some(FnArg::Receiver(receiver)) = sig.inputs.first_mut() else { return Ok(None) };
    match &receiver.kind {
        ReceiverKind::Reference(_, _, None) => Ok(Some(Receiver::Reference)),
        ReceiverKind::Reference(_, _, Some(_)) => Err(Error::new_spanned(
            &*receiver,
            "an effect can run many times, so an `#[effect_fn]` cannot hold `&mut self`",
        )),
        _ => Ok(Some(Receiver::Value { mutable: receiver.mutability.take().is_some() })),
    }
}

/// The names the parameters bind and how each run rebinds them. A `mut` parameter loses its
/// `mut`, which moves to the per-run binding, since the function itself only clones it.
fn take_parameters(sig: &mut Signature) -> HashMap<String, Rebinding> {
    let mut names = HashMap::new();
    for input in &mut sig.inputs {
        if let FnArg::Typed(typed) = input {
            take_bindings(&mut typed.pat, &mut names);
        }
    }
    names
}

fn take_bindings(pat: &mut Pat, names: &mut HashMap<String, Rebinding>) {
    match pat {
        Pat::Ident(binding) => {
            let mutable = binding.mutability.take().is_some();
            let rebinding = if mutable { Rebinding::Mutable } else { Rebinding::Immutable };
            names.insert(binding.ident.to_string(), rebinding);
        }
        Pat::Tuple(tuple) => tuple.elems.iter_mut().for_each(|pat| take_bindings(pat, names)),
        Pat::TupleStruct(tuple) => tuple.elems.iter_mut().for_each(|pat| take_bindings(pat, names)),
        Pat::Struct(fields) => {
            fields.fields.iter_mut().for_each(|field| take_bindings(&mut field.pat, names));
        }
        Pat::Paren(paren) => take_bindings(&mut paren.pat, names),
        Pat::Type(typed) => take_bindings(&mut typed.pat, names),
        _ => {}
    }
}

/// `tokens` with `self` replaced by the local standing for it; `self::path` stays.
fn rename_self(tokens: TokenStream) -> TokenStream {
    let tokens: Vec<TokenTree> = tokens.into_iter().collect();
    let mut renamed = Vec::with_capacity(tokens.len());
    for (index, token) in tokens.iter().enumerate() {
        renamed.push(match token {
            TokenTree::Ident(ident) if ident == "self" && !starts_path(&tokens, index + 1) => {
                TokenTree::Ident(Ident::new(SELF_NAME, Span::mixed_site().located_at(ident.span())))
            }
            TokenTree::Group(group) => {
                let mut regrouped = Group::new(group.delimiter(), rename_self(group.stream()));
                regrouped.set_span(group.span());
                TokenTree::Group(regrouped)
            }
            other => other.clone(),
        });
    }
    renamed.into_iter().collect()
}

fn starts_path(tokens: &[TokenTree], index: usize) -> bool {
    matches!(tokens.get(index), Some(TokenTree::Punct(colon)) if colon.as_char() == ':')
}

#[cfg(test)]
mod tests {
    use quote::quote;

    use super::*;

    fn parsed(args: TokenStream) -> syn::Result<Args> {
        syn::parse2(args)
    }

    #[test]
    fn without_a_name_the_span_is_derived() {
        for args in [quote!(), quote!(requires(Store, dyn Clock))] {
            assert!(parsed(args).is_ok_and(|args| matches!(args.span, SpanName::Derived)));
        }
    }

    #[test]
    fn a_name_or_no_span_replaces_the_derived_span() {
        let named = parsed(quote!("checkout", requires(Store)));
        assert!(named.is_ok_and(|args| {
            matches!(&args.span, SpanName::Named(name) if name.value() == "checkout")
                && args.requires.len() == 1
        }));
        for args in [quote!(no_span), quote!(no_span, requires(Store, Clock),)] {
            assert!(parsed(args).is_ok_and(|args| matches!(args.span, SpanName::Omitted)));
        }
    }

    #[test]
    fn a_name_and_no_span_are_rejected_together() {
        let error = parsed(quote!("checkout", no_span)).err().map(|error| error.to_string());
        assert!(error.is_some_and(|message| message.contains("contradict")));
    }
}
