//! `#[layer]`: a named environment proved by one layer per service.

use std::collections::HashSet;

use proc_macro2::{Span, TokenStream};
use quote::{ToTokens, format_ident, quote};
use syn::{
    Error, Fields, Ident, ItemStruct, Member, Path, Type, TypeParamBound, Visibility, parse_quote,
};

use crate::krate;

/// One service of an environment: the field holding its witness and the layer parameter.
pub(crate) struct Part {
    pub(crate) member: Member,
    pub(crate) parameter: Ident,
    pub(crate) service: Type,
}

pub(crate) fn expand(args: TokenStream, item: TokenStream) -> syn::Result<TokenStream> {
    if !args.is_empty() {
        return Err(Error::new_spanned(args, "`#[layer]` takes no arguments"));
    }
    let mut environment: ItemStruct = syn::parse2(item)?;
    if !environment.generics.params.is_empty() {
        return Err(Error::new_spanned(
            &environment.generics,
            "a layer struct lists concrete services, so it cannot be generic",
        ));
    }
    let k = krate::effect_std();
    let parts = witness_fields(&mut environment.fields, &k)?;
    environment.attrs.push(parse_quote! {
        #[derive(
            ::core::clone::Clone,
            ::core::marker::Copy,
            ::core::cmp::PartialEq,
            ::core::cmp::Eq,
            ::core::hash::Hash,
        )]
    });
    reject_duplicates(parts.iter().map(|part| &part.service))?;
    let (name, vis) = (&environment.ident, &environment.vis);
    let has = has_impls(&k, &TokenStream::new(), &quote!(#name), &parts);
    let layer = layer_fn(&k, vis, &environment.fields, &parts);
    let debug = debug_impl(&k, name, &parts);
    Ok(quote! {
        #environment
        #has
        impl #name {
            #layer
        }
        #debug
    })
}

/// Replaces each service field with a private witness of the service.
fn witness_fields(fields: &mut Fields, k: &TokenStream) -> syn::Result<Vec<Part>> {
    if fields.is_empty() {
        return Err(Error::new(Span::call_site(), "a layer struct lists at least one service"));
    }
    let mut parts = Vec::with_capacity(fields.len());
    let mut taken = HashSet::new();
    for (index, field) in fields.iter_mut().enumerate() {
        let service = field.ty.clone();
        let (member, parameter) = match &field.ident {
            Some(ident) => (Member::Named(ident.clone()), ident.clone()),
            None => (Member::from(index), parameter_name(&service, &mut taken)),
        };
        field.ty = parse_quote!(#k::ServiceWitness<#service>);
        field.vis = Visibility::Inherited;
        parts.push(Part { member, parameter, service });
    }
    Ok(parts)
}

/// `cart_store` for `shop::CartStore` or `dyn shop::CartStore`, numbered when two services
/// share a name.
fn parameter_name(service: &Type, taken: &mut HashSet<String>) -> Ident {
    let base = named_path(service)
        .and_then(|path| path.segments.last())
        .map(|last| snake_case(&last.ident.to_string()))
        .filter(|name| syn::parse_str::<Ident>(name).is_ok())
        .unwrap_or_else(|| String::from("service"));
    let mut name = base.clone();
    let mut suffix = 2;
    while !taken.insert(name.clone()) {
        name = format!("{base}_{suffix}");
        suffix += 1;
    }
    format_ident!("{name}")
}

/// The path naming a service type: the type's own, or the trait's of a trait object.
fn named_path(service: &Type) -> Option<&Path> {
    match service {
        Type::Path(path) => Some(&path.path),
        Type::TraitObject(object) => object.bounds.iter().find_map(|bound| match bound {
            TypeParamBound::Trait(bound) => Some(&bound.path),
            _ => None,
        }),
        _ => None,
    }
}

fn snake_case(name: &str) -> String {
    let mut snake = String::with_capacity(name.len() + 4);
    for (index, c) in name.chars().enumerate() {
        if c.is_uppercase() && index > 0 {
            snake.push('_');
        }
        snake.extend(c.to_lowercase());
    }
    snake
}

/// Listing a service twice would implement `Has` for it twice.
pub(crate) fn reject_duplicates<'a>(services: impl Iterator<Item = &'a Type>) -> syn::Result<()> {
    let mut seen = HashSet::new();
    for service in services {
        if !seen.insert(service.to_token_stream().to_string()) {
            return Err(Error::new_spanned(service, "this service is listed twice"));
        }
    }
    Ok(())
}

/// `Has<S>` for each part of `environment`, proved by the part's witness field.
pub(crate) fn has_impls(
    k: &TokenStream,
    generics: &TokenStream,
    environment: &TokenStream,
    parts: &[Part],
) -> TokenStream {
    parts
        .iter()
        .map(|Part { member, service, .. }| {
            quote! {
                impl #generics #k::Has<#service> for #environment {
                    fn witness(&self) -> #k::ServiceWitness<#service> {
                        self.#member
                    }
                }
            }
        })
        .collect()
}

fn layer_fn(k: &TokenStream, vis: &Visibility, fields: &Fields, parts: &[Part]) -> TokenStream {
    let parameters: Vec<&Ident> = parts.iter().map(|part| &part.parameter).collect();
    let services = parts.iter().map(|part| &part.service);
    let witnesses = parameters.iter().map(|parameter| quote!(#parameter.witness()));
    let environment = match fields {
        Fields::Named(_) => quote!(Self { #(#parameters: #witnesses),* }),
        _ => quote!(Self(#(#witnesses),*)),
    };
    quote! {
        /// A layer providing every service this struct lists, merged from one layer per service.
        #vis fn layer<E, RIn>(
            #(#parameters: #k::Layer<#k::Single<#services>, E, RIn>),*
        ) -> #k::Layer<Self, E, RIn>
        where
            E: ::core::marker::Send + ::core::marker::Sync + 'static,
            RIn: 'static,
        {
            let environment = #environment;
            #k::Layer::from_parts(environment, ::std::vec![#(#parameters.into_raw()),*])
        }
    }
}

fn debug_impl(k: &TokenStream, name: &Ident, parts: &[Part]) -> TokenStream {
    let services = parts.iter().map(|part| &part.service);
    quote! {
        impl ::core::fmt::Debug for #name {
            fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                f.debug_tuple(::core::stringify!(#name))
                    #(.field(&<#services as #k::Service>::ID))*
                    .finish()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(services: &[Type]) -> Vec<String> {
        let mut taken = HashSet::new();
        services.iter().map(|service| parameter_name(service, &mut taken).to_string()).collect()
    }

    #[test]
    fn parameters_are_named_after_service_types_and_traits() {
        let services: [Type; 4] = [
            parse_quote!(shop::CartStore),
            parse_quote!(dyn shop::PriceList),
            parse_quote!(dyn Clock + Send),
            parse_quote!(dyn other::Clock),
        ];
        assert_eq!(names(&services), ["cart_store", "price_list", "clock", "clock_2"]);
    }
}
