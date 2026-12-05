//! `merge_layers!`, `provide_service!`, and `provide!`. Coherence forbids a blanket
//! `impl<S, Rest: Has<T>> Has<T> for Provided<S, Rest>`, so each expansion defines a local
//! environment with one `Has` implementation per service it names.

use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote};
use syn::parse::{ParseStream, Parser};
use syn::punctuated::Punctuated;
use syn::{Error, Expr, Ident, Member, Path, Token, Type, TypePath, bracketed, token};

use crate::krate;
use crate::layer::{Part, has_impls, reject_duplicates};

/// A layer or service value and the services it provides.
struct Provided {
    services: Vec<Type>,
    expr: Expr,
}

/// `[A, B] => expr`, `A => expr`, or `expr` whose service the macro reads from it.
fn parse_provided(input: ParseStream<'_>) -> syn::Result<Provided> {
    if input.peek(token::Bracket) {
        let services;
        bracketed!(services in input);
        let services = Punctuated::<Type, Token![,]>::parse_terminated(&services)?;
        input.parse::<Token![=>]>()?;
        return Ok(Provided { services: services.into_iter().collect(), expr: input.parse()? });
    }
    let fork = input.fork();
    if fork.parse::<Type>().is_ok() && fork.peek(Token![=>]) {
        let service = input.parse()?;
        input.parse::<Token![=>]>()?;
        return Ok(Provided { services: vec![service], expr: input.parse()? });
    }
    let expr: Expr = input.parse()?;
    let service = service_of(&expr).ok_or_else(|| {
        Error::new_spanned(&expr, "cannot tell which service this provides: write `Service => …`")
    })?;
    Ok(Provided { services: vec![service], expr })
}

/// The service a value or single-service layer provides, read from its syntax: the owner of an
/// associated function (`CartStore::layer(…)`), a struct literal or tuple-struct constructor
/// (`CartStore { … }`), or the argument of `Layer::succeed(…)`.
fn service_of(expr: &Expr) -> Option<Type> {
    match expr {
        Expr::Call(call) => {
            let Expr::Path(callee) = &*call.func else { return None };
            if callee.qself.is_some() {
                return None;
            }
            let segments = &callee.path.segments;
            if segments.len() == 1 {
                let name = segments.first()?.ident.to_string();
                return name
                    .starts_with(char::is_uppercase)
                    .then(|| path_type(callee.path.clone()));
            }
            let owner = Path {
                leading_colon: callee.path.leading_colon,
                segments: segments.iter().take(segments.len() - 1).cloned().collect(),
            };
            if owner.segments.last()?.ident == "Layer" {
                return call.args.first().and_then(service_of);
            }
            Some(path_type(owner))
        }
        Expr::Struct(literal) if literal.qself.is_none() => Some(path_type(literal.path.clone())),
        Expr::MethodCall(call) => service_of(&call.receiver),
        Expr::Paren(paren) => service_of(&paren.expr),
        Expr::Group(group) => service_of(&group.expr),
        _ => None,
    }
}

fn path_type(path: Path) -> Type {
    Type::Path(TypePath { attrs: Vec::new(), qself: None, path })
}

fn single_service(provided: &Provided) -> syn::Result<&Type> {
    match provided.services.as_slice() {
        [service] => Ok(service),
        _ => Err(Error::new_spanned(
            &provided.expr,
            "write the one service this provides: `Service => …`",
        )),
    }
}

pub(crate) fn merge_layers(input: TokenStream) -> syn::Result<TokenStream> {
    let (k, input) = krate::split(input)?;
    let layers = (|input: ParseStream<'_>| {
        Punctuated::<Provided, Token![,]>::parse_terminated_with(input, parse_provided)
    })
    .parse2(input)?;
    if layers.is_empty() {
        return Err(Error::new(Span::call_site(), "`merge_layers!` takes at least one layer"));
    }
    let mut parts = Vec::with_capacity(layers.len());
    for (index, layer) in layers.iter().enumerate() {
        let service = single_service(layer)?.clone();
        parts.push(Part {
            member: Member::from(index),
            parameter: format_ident!("layer_{index}"),
            service,
        });
    }
    reject_duplicates(parts.iter().map(|part| &part.service))?;
    let environment = Ident::new("__EffectMergedEnvironment", Span::mixed_site());
    let has = has_impls(&k, &TokenStream::new(), &quote!(#environment), &parts);
    let (services, parameters): (Vec<_>, Vec<_>) =
        parts.iter().map(|part| (&part.service, &part.parameter)).unzip();
    let exprs = layers.iter().map(|layer| &layer.expr);
    Ok(quote! {{
        struct #environment(#(#k::ServiceWitness<#services>),*);
        #has
        fn __effect_merge<__E, __RIn>(
            #(#parameters: #k::Layer<#k::Single<#services>, __E, __RIn>),*
        ) -> #k::Layer<#environment, __E, __RIn>
        where
            __E: ::core::marker::Send + ::core::marker::Sync + 'static,
            __RIn: 'static,
        {
            let environment = #environment(#(#parameters.witness()),*);
            #k::Layer::from_parts(environment, ::std::vec![#(#parameters.into_raw()),*])
        }
        __effect_merge(#(#exprs),*)
    }})
}

/// The arguments of `provide_service!` and `provide!`.
struct Provision {
    provided: Provided,
    effect: Expr,
    remaining: Vec<Type>,
}

fn parse_provision(input: ParseStream<'_>) -> syn::Result<Provision> {
    let provided = parse_provided(input)?;
    input.parse::<Token![,]>()?;
    input.parse::<Token![in]>()?;
    input.parse::<Token![:]>()?;
    let effect = input.parse()?;
    let mut remaining = Vec::new();
    if input.parse::<Option<Token![,]>>()?.is_some() && !input.is_empty() {
        let keyword: Ident = input.parse()?;
        if keyword != "remaining" {
            return Err(Error::new(keyword.span(), "expected `remaining: [Service, …]`"));
        }
        input.parse::<Token![:]>()?;
        let services;
        bracketed!(services in input);
        remaining =
            Punctuated::<Type, Token![,]>::parse_terminated(&services)?.into_iter().collect();
        input.parse::<Option<Token![,]>>()?;
    }
    Ok(Provision { provided, effect, remaining })
}

/// The local environment of a partial provision: a witness per provided service, then the
/// environment `__Rest` the effect still requires, which proves each remaining service.
fn partial_environment(
    k: &TokenStream,
    provision: &Provision,
) -> syn::Result<(Ident, TokenStream)> {
    let provided = &provision.provided.services;
    reject_duplicates(provided.iter().chain(&provision.remaining))?;
    let environment = Ident::new("__EffectProvided", Span::mixed_site());
    let parts: Vec<Part> = provided
        .iter()
        .enumerate()
        .map(|(index, service)| Part {
            member: Member::from(index),
            parameter: format_ident!("service_{index}"),
            service: service.clone(),
        })
        .collect();
    let has = has_impls(k, &quote!(<__Rest: 'static>), &quote!(#environment<__Rest>), &parts);
    let rest = Member::from(provided.len());
    let remaining = provision.remaining.iter().map(|service| {
        quote! {
            impl<__Rest: #k::Has<#service>> #k::Has<#service> for #environment<__Rest> {
                fn witness(&self) -> #k::ServiceWitness<#service> {
                    <__Rest as #k::Has<#service>>::witness(&self.#rest)
                }
            }
        }
    });
    let definition = quote! {
        // Never built: the type stands for an environment proving the provided services and,
        // through `__Rest`, the remaining ones.
        struct #environment<__Rest>(#(#k::ServiceWitness<#provided>,)* __Rest);
        #has
        #(#remaining)*
    };
    Ok((environment, definition))
}

pub(crate) fn provide_service(input: TokenStream) -> syn::Result<TokenStream> {
    let (k, input) = krate::split(input)?;
    let provision = parse_provision.parse2(input)?;
    let service = single_service(&provision.provided)?;
    let (environment, definition) = partial_environment(&k, &provision)?;
    let remaining = &provision.remaining;
    let (effect, value) = (&provision.effect, &provision.provided.expr);
    // A trait object is provided shared: `value` is an `Arc` of any implementation.
    let (parameter, provide) = if matches!(service, Type::TraitObject(_)) {
        (quote!(::std::sync::Arc<#service>), quote!(provide_service_arc_retyped))
    } else {
        (quote!(#service), quote!(provide_service_retyped))
    };
    Ok(quote! {{
        #definition
        fn __effect_provide<__A, __E, __Rest>(
            effect: #k::Effect<__A, __E, #environment<__Rest>>,
            service: #parameter,
        ) -> #k::Effect<__A, __E, __Rest>
        where
            __A: ::core::marker::Send + 'static,
            __E: ::core::marker::Send + ::core::marker::Sync + 'static,
            __Rest: 'static #(+ #k::Has<#remaining>)*,
        {
            #k::__private::#provide(effect, service)
        }
        __effect_provide(#effect, #value)
    }})
}

pub(crate) fn provide(input: TokenStream) -> syn::Result<TokenStream> {
    let (k, input) = krate::split(input)?;
    let provision = parse_provision.parse2(input)?;
    let (environment, definition) = partial_environment(&k, &provision)?;
    let (provided, remaining) = (&provision.provided.services, &provision.remaining);
    let (effect, layer) = (&provision.effect, &provision.provided.expr);
    Ok(quote! {{
        #definition
        fn __effect_provide<__A, __E, __Rest, __Out>(
            effect: #k::Effect<__A, __E, #environment<__Rest>>,
            layer: #k::Layer<__Out, __E>,
        ) -> #k::Effect<__A, __E, __Rest>
        where
            __A: ::core::marker::Send + 'static,
            __E: ::core::clone::Clone + ::core::marker::Send + ::core::marker::Sync + 'static,
            __Out: 'static #(+ #k::Has<#provided>)*,
            __Rest: 'static #(+ #k::Has<#remaining>)*,
        {
            #k::__private::provide_layer_retyped(effect, layer)
        }
        __effect_provide(#effect, #layer)
    }})
}
