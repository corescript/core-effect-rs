//! `#[service]`: a `Service` implementation and the helpers to use and provide it, for a struct
//! or enum, or for the trait object of a trait.

use proc_macro2::{Span, TokenStream};
use quote::{quote, quote_spanned};
use syn::{Error, Generics, Ident, Item, ItemTrait, LitStr, TraitItem, Visibility, parse_quote};

use crate::krate;

pub(crate) fn expand(args: TokenStream, item: TokenStream) -> syn::Result<TokenStream> {
    let id = identifier(args)?;
    let k = krate::effect_std();
    match syn::parse2(item)? {
        Item::Struct(service) => {
            reject_generics(&service.generics)?;
            let impls = value_service(&k, &service.vis, &service.ident, id.as_ref());
            Ok(quote!(#service #impls))
        }
        Item::Enum(service) => {
            reject_generics(&service.generics)?;
            let impls = value_service(&k, &service.vis, &service.ident, id.as_ref());
            Ok(quote!(#service #impls))
        }
        Item::Trait(service) => {
            reject_generics(&service.generics)?;
            Ok(trait_service(&k, service, id.as_ref()))
        }
        _ => Err(Error::new(
            Span::call_site(),
            "`#[service]` applies to a trait, a struct, or an enum",
        )),
    }
}

/// The identifier `#[service("namespace/Name")]` gives, or `None` for a bare `#[service]`.
fn identifier(args: TokenStream) -> syn::Result<Option<LitStr>> {
    if args.is_empty() {
        return Ok(None);
    }
    syn::parse2(args).map(Some).map_err(|error| {
        Error::new(
            error.span(),
            "expected the service's identifier, or nothing to name it after its path: \
             `#[service(\"namespace/Name\")]` or `#[service]`",
        )
    })
}

/// The `Service::ID` of `ident`: the identifier given, or `<module path>::<ident>`.
fn id_expr(id: Option<&LitStr>, ident: &Ident) -> TokenStream {
    match id {
        Some(id) => quote!(#id),
        None => quote!(::core::concat!(::core::module_path!(), "::", ::core::stringify!(#ident))),
    }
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

fn value_service(
    k: &TokenStream,
    vis: &Visibility,
    ident: &Ident,
    id: Option<&LitStr>,
) -> TokenStream {
    let id = id_expr(id, ident);
    let bounds = quote!(E: ::core::marker::Send + ::core::marker::Sync + 'static);
    let shared = shared_helpers(k, vis);
    quote! {
        impl #k::Service for #ident {
            const ID: &'static str = #id;
        }

        impl #ident {
            #shared

            /// A layer providing `service`, shared by every use.
            #vis fn layer<E, In>(service: Self) -> #k::Layer<#k::Single<Self>, E, In>
            where
                #bounds,
                In: 'static,
            {
                #k::Layer::succeed(service)
            }

            /// A layer providing this service, shared by every use.
            #vis fn into_layer<E, In>(self) -> #k::Layer<#k::Single<Self>, E, In>
            where
                #bounds,
                In: 'static,
            {
                #k::Layer::succeed(self)
            }

            /// A layer providing the service `effect` produces.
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

/// The trait, with default methods that build layers from an implementation, and the service
/// `dyn Trait` with its helpers.
fn trait_service(k: &TokenStream, mut service: ItemTrait, id: Option<&LitStr>) -> TokenStream {
    let ident = service.ident.clone();
    let id = id_expr(id, &ident);
    service.items.extend(implementation_layers(k, &ident));
    let shared = shared_helpers(k, &service.vis);
    let implementation = quote_spanned! {ident.span()=>
        impl #k::Service for dyn #ident {
            const ID: &'static str = #id;
        }
    };
    quote! {
        #service
        #implementation

        impl dyn #ident {
            #shared
        }
    }
}

/// Default methods turning an implementation of the trait `ident` into a layer providing it as
/// `dyn ident`. They require `Self: Sized`, so the trait stays dyn compatible.
fn implementation_layers(k: &TokenStream, ident: &Ident) -> [TraitItem; 4] {
    let service = quote!(dyn #ident);
    let output = quote!(#k::Layer<#k::Single<#service>, E, In>);
    let bounds = quote! {
        Self: ::core::marker::Sized
            + ::core::marker::Send
            + ::core::marker::Sync
            + 'static,
        E: ::core::marker::Send + ::core::marker::Sync + 'static,
        In: 'static,
    };
    let share = quote! {
        |service: Self| ::std::sync::Arc::new(service) as ::std::sync::Arc<#service>
    };
    let doc = |text: &str| format!("{text} `dyn {ident}`.");
    let (into_layer, layer) = (
        doc("A layer providing this implementation, shared by every use, as"),
        doc("A layer providing `service`, shared by every use, as"),
    );
    let layer_effect = doc("A layer providing the implementation `effect` produces as");
    let layer_scoped = doc(
        "A layer providing the implementation `scoped` produces, releasing what it acquires when \
         the layer's last dependent finishes, as",
    );
    [
        parse_quote! {
            #[doc = #into_layer]
            fn into_layer<E, In>(self) -> #output
            where
                #bounds
            {
                #k::Layer::succeed_arc((#share)(self))
            }
        },
        parse_quote! {
            #[doc = #layer]
            fn layer<E, In>(service: Self) -> #output
            where
                #bounds
            {
                #k::Layer::succeed_arc((#share)(service))
            }
        },
        parse_quote! {
            #[doc = #layer_effect]
            fn layer_effect<E, In>(effect: #k::Effect<Self, E, In>) -> #output
            where
                #bounds
            {
                #k::Layer::effect_arc(#k::Effectful::map(effect, #share))
            }
        },
        parse_quote! {
            #[doc = #layer_scoped]
            fn layer_scoped<E, In>(scoped: #k::ScopedEffect<Self, E, In>) -> #output
            where
                #bounds
            {
                #k::Layer::scoped_arc(#k::Effectful::map(scoped, #share))
            }
        },
    ]
}

/// The helpers every service gets, on the service type `Self`, sized or not.
fn shared_helpers(k: &TokenStream, vis: &Visibility) -> TokenStream {
    let bounds = quote!(E: ::core::marker::Send + ::core::marker::Sync + 'static);
    quote! {
        /// Succeeds with this service from the environment, which `R` proves provides it.
        #vis fn get<E, R>() -> #k::Effect<::std::sync::Arc<Self>, E, R>
        where
            #bounds,
            R: #k::Has<Self>,
        {
            #k::Effect::service::<Self>()
        }

        /// Runs the effect `f` builds from this service.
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
            #k::Effectful::flat_map(#k::Effect::service::<Self>(), f)
        }

        /// Succeeds with the value `f` computes from this service.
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
            #k::Effectful::map(
                #k::Effect::service::<Self>(),
                move |service: ::std::sync::Arc<Self>| f(&*service),
            )
        }

        /// A layer providing the shared `service`.
        #vis fn layer_arc<E, In>(
            service: ::std::sync::Arc<Self>,
        ) -> #k::Layer<#k::Single<Self>, E, In>
        where
            #bounds,
            In: 'static,
        {
            #k::Layer::succeed_arc(service)
        }
    }
}
