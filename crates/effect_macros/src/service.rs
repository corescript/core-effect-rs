//! `#[service("namespace/Name")]`: a `Service` implementation and the helpers to use it.

use proc_macro2::TokenStream;
use quote::quote;
use syn::{Error, Generics, Ident, Item, LitStr, Visibility};

use crate::krate;

pub(crate) fn expand(args: TokenStream, item: TokenStream) -> syn::Result<TokenStream> {
    let id: LitStr = syn::parse2(args).map_err(|error| {
        Error::new(
            error.span(),
            "expected the service's identifier: `#[service(\"namespace/Name\")]`",
        )
    })?;
    let item: Item = syn::parse2(item)?;
    let (vis, ident, generics) = match &item {
        Item::Struct(service) => (&service.vis, &service.ident, &service.generics),
        Item::Enum(service) => (&service.vis, &service.ident, &service.generics),
        _ => return Err(Error::new(id.span(), "`#[service]` applies to a struct or an enum")),
    };
    reject_generics(generics)?;
    let impls = implementation(&krate::effect_std(), vis, ident, &id);
    Ok(quote!(#item #impls))
}

fn reject_generics(generics: &Generics) -> syn::Result<()> {
    if generics.params.is_empty() {
        return Ok(());
    }
    Err(Error::new_spanned(
        generics,
        "a service is one type under one identifier, so it cannot be generic",
    ))
}

fn implementation(k: &TokenStream, vis: &Visibility, ident: &Ident, id: &LitStr) -> TokenStream {
    let bounds = quote!(E: ::core::marker::Send + ::core::marker::Sync + 'static);
    quote! {
        impl #k::Service for #ident {
            const ID: &'static str = #id;
        }

        impl #ident {
            /// Succeeds with this service from the environment, which `R` proves provides it.
            #[must_use]
            #vis fn get<E, R>() -> #k::Effect<::std::sync::Arc<Self>, E, R>
            where
                #bounds,
                R: #k::Has<Self>,
            {
                #k::Effect::service::<Self>()
            }

            /// Runs the effect `f` builds from this service.
            #[must_use]
            #vis fn use_effect<A, E, R>(
                f: impl ::core::ops::Fn(::std::sync::Arc<Self>) -> #k::Effect<A, E, R>
                    + ::core::marker::Send
                    + ::core::marker::Sync
                    + 'static,
            ) -> #k::Effect<A, E, R>
            where
                A: ::core::marker::Send + 'static,
                #bounds,
                R: #k::Has<Self>,
            {
                #k::Effect::service::<Self>().flat_map(f)
            }

            /// Succeeds with the value `f` computes from this service.
            #[must_use]
            #vis fn use_sync<A, E, R>(
                f: impl ::core::ops::Fn(&Self) -> A
                    + ::core::marker::Send
                    + ::core::marker::Sync
                    + 'static,
            ) -> #k::Effect<A, E, R>
            where
                A: ::core::marker::Send + 'static,
                #bounds,
                R: #k::Has<Self>,
            {
                #k::Effect::service::<Self>()
                    .map(move |service: ::std::sync::Arc<Self>| f(&service))
            }

            /// A layer providing `service`, shared by every use.
            #[must_use]
            #vis fn layer<E, In>(service: Self) -> #k::Layer<#k::Single<Self>, E, In>
            where
                #bounds,
                In: 'static,
            {
                #k::Layer::succeed(service)
            }

            /// A layer providing the service `effect` produces.
            #[must_use]
            #vis fn layer_effect<E, In>(
                effect: #k::Effect<Self, E, In>,
            ) -> #k::Layer<#k::Single<Self>, E, In>
            where
                #bounds,
                In: 'static,
            {
                #k::Layer::effect(effect)
            }

            /// A layer providing the service `scoped` produces; what it acquires is released when
            /// the layer's last dependent finishes.
            #[must_use]
            #vis fn layer_scoped<E, In>(
                scoped: #k::ScopedEffect<Self, E, In>,
            ) -> #k::Layer<#k::Single<Self>, E, In>
            where
                #bounds,
                In: 'static,
            {
                #k::Layer::scoped(scoped)
            }
        }
    }
}
