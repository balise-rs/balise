//! `#[balise::guard]`: a function run before every route and channel of its module and of
//! the modules under it, as if each handler took its parameters.

use balise_core::error_codes::CMP0050;
use proc_macro2::{Span, TokenStream};
use quote::{ToTokens, format_ident, quote, quote_spanned};
use syn::spanned::Spanned;
use syn::{FnArg, ItemFn, ReturnType, Type};

use crate::error;
use crate::route::mentions;

/// What a guard cannot take: what belongs to each route.
const ROUTE_ONLY: &[(&str, &str)] = &[
    ("Body", "the body"),
    ("Query", "the query string"),
    ("Path", "the path"),
    ("PageParams", "the page"),
    ("State", "shared state"),
];

pub(crate) fn expand(attr: TokenStream, item: TokenStream) -> syn::Result<TokenStream> {
    let function: ItemFn = syn::parse2(item.clone()).map_err(|_| {
        error(
            item.span(),
            CMP0050,
            &[
                ("function", "this item"),
                ("reason", "it goes on a function"),
            ],
            &[(
                "fix",
                "Put `#[balise::guard]` on an `async fn` of the module it guards.",
            )],
        )
    })?;
    let name = &function.sig.ident;
    let name_text = name.to_string();
    let refuse = |span: Span, reason: &str, fix: &str| {
        error(
            span,
            CMP0050,
            &[("function", &name_text), ("reason", reason)],
            &[("fix", fix)],
        )
    };
    if !attr.is_empty() {
        return Err(refuse(
            attr.span(),
            "it takes no arguments",
            "Write `#[balise::guard]`: it guards the routes of its module and of the modules under it.",
        ));
    }
    if function.sig.asyncness.is_none() {
        return Err(refuse(
            function.sig.fn_token.span(),
            "it is not `async`",
            &format!("Declare it `async fn {name_text}(…) -> Result<()>`."),
        ));
    }
    if !function.sig.generics.params.is_empty() {
        return Err(refuse(
            function.sig.generics.span(),
            "it has generic parameters",
            "Name the types of its parameters: `user: CurrentUser`, `db: Db`.",
        ));
    }
    if matches!(function.sig.output, ReturnType::Default) {
        return Err(refuse(
            function.sig.ident.span(),
            "it returns nothing",
            "Return `Result<()>`: `Ok(())` lets the request through, an error refuses it.",
        ));
    }
    let mut types: Vec<&Type> = Vec::new();
    for input in &function.sig.inputs {
        let FnArg::Typed(typed) = input else {
            return Err(refuse(
                input.span(),
                "it takes `self`",
                "Declare it as a free function of the module.",
            ));
        };
        let last = match &*typed.ty {
            Type::Path(path) => path.path.segments.last().map(|s| s.ident.to_string()),
            _ => None,
        };
        if let Some((kind, what)) = ROUTE_ONLY
            .iter()
            .find(|(kind, _)| last.as_deref() == Some(kind))
        {
            return Err(refuse(
                typed.ty.span(),
                &format!("it reads {what}, `{kind}`, which belongs to each route"),
                "Take services only, such as `user: CurrentUser` and `db: Db`; what depends on the route goes in its handler.",
            ));
        }
        types.push(&typed.ty);
    }

    let private = quote!(::balise::__private);
    let check = format_ident!("__balise_guard_{}", name);
    let describe = format_ident!("__balise_describe_guard_{}", name);
    let registration = format_ident!("__BALISE_GUARD_{}", name_text.to_uppercase());
    let description = format_ident!("__BALISE_DESCRIBE_GUARD_{}", name_text.to_uppercase());
    let values: Vec<_> = (0..types.len())
        .map(|i| format_ident!("__value_{}", i))
        .collect();
    let extractions = values.iter().zip(&types).map(|(value, ty)| {
        quote_spanned! {ty.span()=>
            let #value = match #private::extract::<#ty>(request).await {
                ::std::result::Result::Ok(value) => value,
                ::std::result::Result::Err(response) => {
                    return ::core::option::Option::Some(response);
                }
            };
        }
    });
    let mut raised = Vec::new();
    mentions(function.block.to_token_stream(), &mut raised);
    let raised = raised.iter().map(|(path, span)| {
        let line = quote_spanned!(*span=> ::core::line!());
        quote!(#private::describe::Raised { path: #path, line: #line })
    });
    Ok(quote! {
        #function

        #[doc(hidden)]
        fn #check(
            request: &mut #private::Request,
        ) -> ::std::pin::Pin<::std::boxed::Box<
            dyn ::core::future::Future<Output = ::core::option::Option<#private::Response>>
                + ::core::marker::Send
                + '_,
        >> {
            ::std::boxed::Box::pin(async move {
                #(#extractions)*
                #private::guarded(#name(#(#values),*).await, request)
            })
        }

        #private::dev! {
            #[doc(hidden)]
            fn #describe(route: &mut #private::describe::RouteBuilder) {
                #[allow(unused_imports)]
                use #private::describe::{NoParam as _, ParamProbe as _};
                #((&#private::describe::Probe::<#types>::new()).param(route);)*
            }

            #private::__register_guard_description!(#description, #private::describe::GuardDescription {
                module: ::core::module_path!(),
                function: #name_text,
                file: ::core::file!(),
                describe: #describe,
                raised: &[#(#raised),*],
            });
        }

        #private::__register_guard!(#registration, #private::Guard {
            module: ::core::module_path!(),
            function: #name_text,
            file: ::core::file!(),
            line: ::core::line!(),
            check: #check,
        });
    })
}
